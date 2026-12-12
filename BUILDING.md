# Building KeyWeft from source

Install the Rust MSVC toolchain and the Windows C++ build tools on the build machine, then run:

```powershell
cargo build --locked --release
cargo test --locked
```

The build produces `target/release/KeyWeft.exe` with the C runtime linked statically. The executable uses Windows system DLLs. Launching a website hands the URL to the default browser. KeyWeft itself makes no network requests.

For the read-only HID check on a connected BlackWidow V3:

```powershell
cargo test --locked connected_keyboard -- --ignored --nocapture
```

The report format and the HID collection for 1532:024E follow the published implementations. [OpenRazer keyboard driver](https://github.com/openrazer/openrazer/blob/master/driver/razerkbd_driver.c) · [OpenRazer report encoders](https://github.com/openrazer/openrazer/blob/master/driver/razerchromacommon.c) · [OpenRGB device detector](https://github.com/CalcProgrammer1/OpenRGB/blob/master/Controllers/RazerController/RazerControllerDetect.cpp)
