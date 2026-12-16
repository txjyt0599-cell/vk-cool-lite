//! VK345F:9132. libusb-win32 owns interface3; rusb cannot claim it on this machine.
use std::{ffi::c_void, ptr, thread, time::Duration};
type Handle = *mut c_void;
type Result<T> = std::result::Result<T, String>;
pub(super) const SIDE: usize = 240;
const BYTES: usize = SIDE * SIDE * 2 + 16;
const DIM: [u8; 2] = (SIDE as u16).to_be_bytes();
const AL125_MODE:[u8;8] =[0xa6, 2, 0x9c, 0, DIM[0], DIM[1], DIM[0], DIM[1]];
// Inferred from320x240 and360x960: two packed12-bit dimensions.
const HEADER: [u8; 8] = [
    255,
    0,
    0,
    0,
    0,
    (SIDE >> 4) as u8,
    ((SIDE & 15) << 4) as u8,
    DIM[1],
];
fn is_al125(serial: &[u8; 32]) -> bool {
    serial.starts_with(&[0x5a, 0xa5, 0x1a]) && serial[3..].starts_with(b"MCVKA040240*0240S")
}
// Only the prefixes accessed here are part of the binding (libusb-win32 usb.h, pack1).
#[repr(C, packed)]
struct Bus {
    next: *mut Bus,
    prev: *mut Bus,
    name: [u8; 512],
    devices: *mut Device,
}
#[repr(C, packed)]
struct Device {
    next: *mut Device,
    prev: *mut Device,
    name: [u8; 512],
    bus: *mut Bus,
    desc_prefix: [u8; 8],
    vid: u16,
    pid: u16,
}
#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryExW(path: *const u16, file: Handle, flags: u32) -> Handle;
    fn GetProcAddress(module: Handle, name: *const u8) -> Handle;
    fn FreeLibrary(module: Handle) -> i32;
}
struct Module(Handle);
impl Drop for Module {
    fn drop(&mut self) {
        unsafe {
            FreeLibrary(self.0);
        }
    }
}
type Interface = unsafe extern "C" fn(Handle, i32) -> i32;
type Scan = unsafe extern "C" fn() -> i32;
type Control = unsafe extern "C" fn(Handle, i32, i32, i32, i32, *mut u8, i32, i32) -> i32;
type Bulk = unsafe extern "C" fn(Handle, i32, *const u8, i32, i32) -> i32;
pub(super) struct AirDisplay {
    h: Handle,
    claimed: bool,
    release: Interface,
    close: unsafe extern "C" fn(Handle) -> i32,
    control: Control,
    bulk: Bulk,
    frame: Vec<u8>,
    _module: Module,
}
impl Drop for AirDisplay {
    fn drop(&mut self) {
        unsafe {
            if self.claimed {
                (self.release)(self.h, 3);
            }
            (self.close)(self.h);
        }
    }
}
impl AirDisplay {
    pub(super) fn open() -> Result<Option<Self>> {
        let path: Vec<u16> = "libusb0.dll".encode_utf16().chain([0]).collect();
        // The library and its exported functions live at least as long as the claimed handle.
        unsafe {
            let dll = LoadLibraryExW(path.as_ptr(), ptr::null_mut(), 0x800); // LOAD_LIBRARY_SEARCH_SYSTEM32
            if dll.is_null() {
                return Err(format!("libusb0.dll: {}", std::io::Error::last_os_error()));
            }
            let module = Module(dll);
            macro_rules! sym {
                ($name:literal,$ty:ty) => {{
                    let addr = GetProcAddress(dll, concat!($name, "\0").as_ptr());
                    if addr.is_null() {
                        return Err(format!("libusb0 缺少 {}", $name));
                    }
                    std::mem::transmute::<Handle, $ty>(addr)
                }};
            }
            let init = sym!("usb_init", unsafe extern "C" fn());
            let buses = sym!("usb_find_busses", Scan);
            let devices = sym!("usb_find_devices", Scan);
            let head = sym!("usb_get_busses", unsafe extern "C" fn() -> *mut Bus);
            let open = sym!("usb_open", unsafe extern "C" fn(*mut Device) -> Handle);
            let claim = sym!("usb_claim_interface", Interface);
            let release = sym!("usb_release_interface", Interface);
            let close = sym!("usb_close", unsafe extern "C" fn(Handle) -> i32);
            let control = sym!("usb_control_msg", Control);
            let bulk = sym!("usb_bulk_write", Bulk);
            init();
            if buses() < 0 || devices() < 0 {
                return Err("libusb0 枚举失败".into());
            }
            let mut bus = head();
            while !bus.is_null() {
                let mut dev = (*bus).devices;
                while !dev.is_null() {
                    if (*dev).vid == 0x345f && (*dev).pid == 0x9132 {
                        let h = open(dev);
                        if h.is_null() {
                            return Err("风冷屏打开失败，请关闭其他控屏软件".into());
                        }
                        let mut air = Self {
                            h,
                            claimed: false,
                            release,
                            close,
                            control,
                            bulk,
                            frame: vec![0; BYTES],
                            _module: module,
                        };
                        let n = claim(h, 3);
                        if n < 0 {
                            return Err(format!("风冷接口3 占用或驱动异常 ({n})"));
                        }
                        air.claimed = true;
                        air.enable()?;
                        return Ok(Some(air));
                    }
                    dev = (*dev).next;
                }
                bus = (*bus).next;
            }
            Ok(None)
        }
    }
    fn report(&self, mut cmd: [u8; 8]) -> Result<[u8; 8]> {
        let mut reply = [0; 8];
        for (kind, req, data) in [(0x21, 9, &mut cmd), (0xa1, 1, &mut reply)] {
            let n =
                unsafe { (self.control)(self.h, kind, req, 0x300, 0, data.as_mut_ptr(), 8, 2000) };
            if n != 8 {
                return Err(format!("HID{kind:02x} 返回{n}/8"));
            }
        }
        Ok(reply)
    }
    fn read(&self, addr: u16) -> Result<u8> {
        let [a, b] = addr.to_be_bytes();
        let reply = self.report([0xb5, a, b, 0, 0, 0, 0, 0])?;
        if reply[..3] != [0xb5, a, b] {
            return Err(format!("风冷寄存器{addr:04x} 应答不匹配"));
        }
        Ok(reply[3])
    }
    fn write(&self, addr: u16, v: u8) -> Result<()> {
        let [a, b] = addr.to_be_bytes();
        self.report([0xb6, a, b, v, 0, 0, 0, 0])?;
        Ok(())
    }
    fn command(&self, cmd: [u8; 8], poll: u16, delay: u64) -> Result<()> {
        self.report(cmd)?;
        thread::sleep(Duration::from_millis(delay));
        for _ in 0..100 {
            if self.read(poll)? == 0 {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(1));
        }
        Err(format!("风冷初始化{poll:04x} 超时"))
    }
    fn enable(&self) -> Result<()> {
        // Another panel shares this PID. Never write timing registers before checking both labels.
        let id = [
            self.read(0x30)?,
            self.read(0x31)?,
            self.read(0xf000)?,
            self.read(0xf001)?,
            self.read(0xf002)?,
        ];
        if id != [2, 5, 0xb7, 0x16, 0x0a] {
            return Err(format!("未支持的345F:9132 面板{id:02x?}"));
        }
        // Both A04 and A08 use the same labels. Never program an unknown panel.
        let mut serial = [0u8; 32];
        for (i, part) in serial.chunks_exact_mut(8).enumerate() {
            let addr = (0x001fe0u32 + i as u32 * 8).to_be_bytes();
            part.copy_from_slice(&self.report([0xf5, addr[1], addr[2], addr[3], 0, 0, 0, 0])?);
        }
        if !is_al125(&serial) {
            return Err("不是 AL125240×240 面板，未写入时序".into());
        }
        // A04: measured intervals are start-to-start, including polling time.
        let issue = |cmd, poll, delay, gap_ms| -> Result<()> {
            let start = std::time::Instant::now();
            self.command(cmd, poll, delay)?;
            thread::sleep(Duration::from_millis(gap_ms).saturating_sub(start.elapsed()));
            Ok(())
        };
        let reset =[0xa6, 3, 3, 0, 0, 0, 0, 0];
        let blank =[0xa6, 5, 0, 0, 0, 0, 0, 0];
        issue(reset, 0xc558, 10, 21)?;
        self.write(0xdeee, 1)?;
        issue([0xa6, 7, 1, 2, 0, 0, 0, 0], 0xc454, 100, 122)?;
        // The reference blanks after bootstrap and again before mode selection.
        issue(blank, 0xc555, 10, 1381)?;
        issue(blank, 0xc555, 10, 25)?;
        self.write(0xf507, self.read(0xf507)? |2)?;
        issue([0xa6, 4, 0, 0, 0, 0, 0, 0], 0xc555, 10, 135)?;
        issue(reset, 0xc558, 10, 32)?;
        issue(
            [0xa6, 1, DIM[0], DIM[1], DIM[0], DIM[1], 0x22, 0],
            0xc555,
            10,
            31,
        )?;
        issue(AL125_MODE, 0xc557, 20, 31)?;
        issue([0xa6, 4, 1, 0, 0, 0, 0, 0], 0xc555, 10, 241)?;
        let settle = std::time::Instant::now();
        self.write(0xf24e, 0)?;
        thread::sleep(Duration::from_millis(530).saturating_sub(settle.elapsed()));
        let status = self.read(0xf242)?;
        if status &8 !=0 {
            return Err(format!("AL125 视频状态异常 f242={status:02x}"));
        }
        self.write(0xf507, self.read(0xf507)? & !2)?;
        self.command([0xa6, 5, 1, 0, 0, 0, 0, 0], 0xc555, 10)
    }
    pub(super) fn send_frame(&mut self, rgb: &[u8]) -> Result<()> {
        encode(rgb, &mut self.frame)?;
        for data in self.frame.chunks(65536).chain(std::iter::once(&[][..])) {
            let p = if data.is_empty() {
                ptr::null()
            } else {
                data.as_ptr()
            };
            let size = data.len() as i32;
            let n = unsafe { (self.bulk)(self.h, 4, p, size, 3000) };
            if n != size {
                return Err(format!("风冷屏写入{n}/{size}"));
            }
        }
        Ok(())
    }
}
// BT.601 studio range, one chroma sample shared by adjacent pixels.
fn yuv(p: &[u8]) -> [i32; 3] {
    let v = u16::from_le_bytes([p[0], p[1]]) as i32;
    let r = (v >> 11) * 255 / 31;
    let g = ((v >> 5) & 63) * 255 / 63;
    let b = (v & 31) * 255 / 31;
    [
        16 + ((66 * r + 129 * g + 25 * b + 128) >> 8),
        -38 * r - 74 * g + 112 * b,
        112 * r - 94 * g - 18 * b,
    ]
}
fn encode(rgb: &[u8], out: &mut [u8]) -> Result<()> {
    if rgb.len() != BYTES - 16 || out.len() != BYTES {
        return Err("风冷帧长度异常".into());
    }
    out[..8].copy_from_slice(&HEADER);
    out[BYTES - 8..].copy_from_slice(&[255, 0xc0, 0, 0, 0, 0, 0, 0]);
    for (pair, dst) in rgb
        .chunks_exact(4)
        .zip(out[8..BYTES - 8].chunks_exact_mut(4))
    {
        let [a, u, v] = yuv(pair);
        let [b, s, t] = yuv(&pair[2..]);
        dst.copy_from_slice(&[
            (128 + ((u + s + 256) >> 9)) as u8,
            a as u8,
            (128 + ((v + t + 256) >> 9)) as u8,
            b as u8,
        ]);
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinguish_same_label_panels() {
        let mut serial = [0xff; 32];
        serial[..3].copy_from_slice(&[0x5a, 0xa5, 0x1a]);
        serial[3..20].copy_from_slice(b"MCVKA040240*0240S");
        assert!(is_al125(&serial));
        serial[3..20].copy_from_slice(b"MCVKA080320*0240S");
        assert!(!is_al125(&serial));
    }
    #[test]
    fn al125_mode_matches_capture() {
        assert_eq!(AL125_MODE, [0xa6, 2, 0x9c, 0, 0, 0xf0, 0, 0xf0]);
    }

    #[test]
    fn al125_wire_frame() {
        let mut out = vec![0; BYTES];
        let mut input = vec![0; 115_200];
        input[..8].copy_from_slice(&[0, 0, 255, 255, 0, 248, 0, 248]);
        encode(&input, &mut out).unwrap();
        assert_eq!(out.len(), 115_216);
        assert_eq!(
            &out[..16],
            &[255, 0, 0, 0, 0, 15, 0, 240, 128, 16, 128, 235, 90, 82, 240, 82]
        );
        assert_eq!(&out[115_208..], &[255, 192, 0, 0, 0, 0, 0, 0]);
        assert_eq!(
            out.chunks(65536).map(|s| s.len()).collect::<Vec<_>>(),
            [65536, 49680]
        );
        assert!(encode(&vec![0; 153_600], &mut out).is_err());
        assert!(encode(&input[..100], &mut out).is_err());
    }
}
