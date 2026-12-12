use std::{
    io,
    mem::{size_of, zeroed},
    ptr::{null, null_mut},
    thread,
    time::Duration,
};
use windows_sys::{
    Win32::{
        Devices::{DeviceAndDriverInstallation::*, HumanInterfaceDevice::*},
        Foundation::*,
        Storage::FileSystem::*,
    },
    core::GUID,
};

pub const ROWS: usize = 6;
pub const COLS: usize = 22;
pub type Frame = [[[u8; 3]; COLS]; ROWS];
const REPORT_LEN: usize = 91; // Windows report ID + 90-byte Razer report.
type Report = [u8; REPORT_LEN];

fn packet(transaction: u8, class: u8, command: u8, size: u8, args: &[u8]) -> Report {
    let mut report = [0; REPORT_LEN];
    report[2] = transaction;
    report[6..9].copy_from_slice(&[size, class, command]);
    report[9..9 + args.len()].copy_from_slice(args);
    report[89] = checksum(&report);
    report
}

fn checksum(report: &Report) -> u8 {
    report[3..89].iter().fold(0, |crc, byte| crc ^ byte)
}

fn row_packet(index: usize, row: &[[u8; 3]; COLS]) -> Report {
    let mut args = [0; 5 + COLS * 3];
    args[2..5].copy_from_slice(&[index as u8, 0, (COLS - 1) as u8]);
    for (out, rgb) in args[5..].chunks_exact_mut(3).zip(row) {
        out.copy_from_slice(rgb);
    }
    packet(0x1f, 0x0f, 0x03, 0x47, &args)
}

struct Devices(HDEVINFO);

impl Drop for Devices {
    fn drop(&mut self) {
        unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

pub struct Keyboard(HANDLE);

impl Drop for Keyboard {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

impl Keyboard {
    pub fn open() -> io::Result<Self> {
        unsafe {
            let mut guid = zeroed::<GUID>();
            HidD_GetHidGuid(&mut guid);
            let devices = Devices(SetupDiGetClassDevsW(
                &guid,
                null(),
                null_mut(),
                DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
            ));
            if devices.0 == INVALID_HANDLE_VALUE as isize {
                return Err(io::Error::last_os_error());
            }
            let mut index = 0;
            let mut last_error = None;
            loop {
                let mut interface = SP_DEVICE_INTERFACE_DATA {
                    cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
                    ..zeroed()
                };
                if SetupDiEnumDeviceInterfaces(devices.0, null(), &guid, index, &mut interface) == 0
                {
                    let err = io::Error::last_os_error();
                    if err.raw_os_error() != Some(ERROR_NO_MORE_ITEMS as i32) {
                        return Err(err);
                    }
                    break;
                }
                index += 1;
                let mut bytes = 0;
                SetupDiGetDeviceInterfaceDetailW(
                    devices.0,
                    &interface,
                    null_mut(),
                    0,
                    &mut bytes,
                    null_mut(),
                );
                if bytes < size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32 {
                    continue;
                }
                let mut buffer = vec![0usize; (bytes as usize).div_ceil(size_of::<usize>())];
                let detail = buffer
                    .as_mut_ptr()
                    .cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
                (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
                if SetupDiGetDeviceInterfaceDetailW(
                    devices.0,
                    &interface,
                    detail,
                    bytes,
                    null_mut(),
                    null_mut(),
                ) == 0
                {
                    continue;
                }
                let path = (*detail).DevicePath.as_ptr();
                let path_offset = (path as usize - detail as usize) / 2;
                let raw = std::slice::from_raw_parts(path, bytes as usize / 2 - path_offset);
                let name = String::from_utf16_lossy(raw).to_ascii_lowercase();
                if !name.starts_with(r"\\?\hid#vid_1532&pid_024e&mi_03") {
                    continue;
                }
                let handle = CreateFileW(
                    path,
                    GENERIC_READ | GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    null(),
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    null_mut(),
                );
                if handle == INVALID_HANDLE_VALUE {
                    last_error = Some(io::Error::last_os_error());
                    continue;
                }
                let device = Self(handle);
                let mut preparsed = zeroed();
                if !HidD_GetPreparsedData(handle, &mut preparsed) {
                    last_error = Some(io::Error::last_os_error());
                    continue;
                }
                let mut caps = HIDP_CAPS::default();
                let status = HidP_GetCaps(preparsed, &mut caps);
                HidD_FreePreparsedData(preparsed);
                if status == HIDP_STATUS_SUCCESS
                    && caps.UsagePage == 0x0c
                    && caps.Usage == 1
                    && caps.FeatureReportByteLength as usize == REPORT_LEN
                {
                    return Ok(device);
                }
                last_error = Some(io::Error::other(format!(
                    "Unexpected BlackWidow HID descriptor ({:04x}:{:04x}, {}-byte feature report)",
                    caps.UsagePage, caps.Usage, caps.FeatureReportByteLength,
                )));
            }
            Err(last_error.unwrap_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "BlackWidow V3 USB interface is unavailable",
                )
            }))
        }
    }

    fn exchange(&self, request: Report) -> io::Result<Report> {
        for delay in [2, 4, 8] {
            if !unsafe { HidD_SetFeature(self.0, request.as_ptr().cast(), REPORT_LEN as u32) } {
                return Err(io::Error::last_os_error());
            }
            thread::sleep(Duration::from_millis(delay));
            let mut reply = [0; REPORT_LEN];
            if !unsafe { HidD_GetFeature(self.0, reply.as_mut_ptr().cast(), REPORT_LEN as u32) } {
                return Err(io::Error::last_os_error());
            }
            if reply[2] == request[2]
                && reply[7..9] == request[7..9]
                && reply[89] == checksum(&reply)
            {
                match reply[1] {
                    2 => return Ok(reply),
                    1 => continue, // Firmware is busy.
                    status => {
                        return Err(io::Error::other(format!(
                            "Keyboard rejected {:02X}/{:02X} (status {:02X})",
                            request[7], request[8], status
                        )));
                    }
                }
            }
        }
        Err(io::Error::other(format!(
            "No matching reply for HID command {:02X}/{:02X}",
            request[7], request[8],
        )))
    }

    #[cfg(test)]
    pub fn identify(&self) -> io::Result<(u8, u8)> {
        let reply = self.exchange(packet(0x3f, 0x00, 0x81, 2, &[]))?;
        Ok((reply[9], reply[10]))
    }

    #[cfg(test)]
    fn brightness(&self) -> io::Result<u8> {
        Ok(self.exchange(packet(0x3f, 0x0f, 0x84, 3, &[0, 0]))?[11])
    }

    pub fn apply_frame(&self, frame: &Frame) -> io::Result<()> {
        // Keep all writes volatile. Per-key brightness is baked into the RGB values.
        self.exchange(packet(0x3f, 0x0f, 0x04, 3, &[0, 0, 255]))?;
        for (index, row) in frame.iter().enumerate() {
            self.exchange(row_packet(index, row))?;
        }
        self.exchange(packet(0x3f, 0x0f, 0x02, 12, &[0, 0, 8]))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_custom_report() {
        let cmd = packet(0x3f, 0x0f, 2, 12, &[0, 0, 8]);
        assert_eq!(&cmd[..12], &[0, 0, 0x3f, 0, 0, 0, 12, 0xf, 2, 0, 0, 8]);
        assert_eq!(cmd[89], 9);
        let row = row_packet(3, &[[1, 2, 3]; COLS]);
        assert_eq!(&row[6..17], &[0x47, 0xf, 3, 0, 0, 3, 0, 21, 1, 2, 3]);
        assert_eq!(&row[77..80], &[1, 2, 3]);
    }

    #[test]
    #[ignore = "requires a connected Razer BlackWidow V3"]
    fn connected_keyboard() {
        let keyboard = Keyboard::open().unwrap();
        println!(
            "Firmware {:?}, brightness {}",
            keyboard.identify().unwrap(),
            keyboard.brightness().unwrap()
        );
    }
}
