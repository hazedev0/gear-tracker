//! Live capture through Npcap's wpcap.dll, loaded at runtime so building needs no Npcap SDK.
//! Read-only: frames are only received, never sent.

use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::ptr;
use std::sync::Arc;

use anyhow::{anyhow, bail, Context, Result};
use libloading::Library;

const ERRBUF_SIZE: usize = 256;
const AF_INET: u16 = 2;

#[repr(C)]
struct PcapIf {
    next: *mut PcapIf,
    name: *mut c_char,
    description: *mut c_char,
    addresses: *mut PcapAddr,
    flags: c_uint,
}

#[repr(C)]
struct PcapAddr {
    next: *mut PcapAddr,
    addr: *mut SockAddr,
    netmask: *mut SockAddr,
    broadaddr: *mut SockAddr,
    dstaddr: *mut SockAddr,
}

#[repr(C)]
struct SockAddr {
    family: u16,
    port: u16,
    addr: [u8; 4],
    zero: [u8; 8],
}

#[repr(C)]
struct BpfProgram {
    len: c_uint,
    insns: *mut c_void,
}

#[repr(C)]
struct TimeVal {
    sec: i32, // `long` is 32-bit on Windows
    usec: i32,
}

#[repr(C)]
struct PktHdr {
    ts: TimeVal,
    caplen: u32,
    len: u32,
}

type FindAllDevs = unsafe extern "C" fn(*mut *mut PcapIf, *mut c_char) -> c_int;
type FreeAllDevs = unsafe extern "C" fn(*mut PcapIf);
type OpenLive = unsafe extern "C" fn(*const c_char, c_int, c_int, c_int, *mut c_char) -> *mut c_void;
type Compile = unsafe extern "C" fn(*mut c_void, *mut BpfProgram, *const c_char, c_int, u32) -> c_int;
type SetFilter = unsafe extern "C" fn(*mut c_void, *mut BpfProgram) -> c_int;
type FreeCode = unsafe extern "C" fn(*mut BpfProgram);
type NextEx = unsafe extern "C" fn(*mut c_void, *mut *mut PktHdr, *mut *const u8) -> c_int;
type Datalink = unsafe extern "C" fn(*mut c_void) -> c_int;
type GetErr = unsafe extern "C" fn(*mut c_void) -> *mut c_char;
type Close = unsafe extern "C" fn(*mut c_void);

pub struct Npcap {
    lib: Library,
}

/// A network adapter Npcap can capture on.
#[derive(Debug, Clone)]
pub struct Device {
    pub name: String,
    pub description: String,
    pub ipv4: Vec<Ipv4Addr>,
}

fn wpcap_path() -> PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    PathBuf::from(root).join("System32").join("Npcap").join("wpcap.dll")
}

/// True if Npcap is installed (its wpcap.dll is where the installer puts it).
pub fn is_installed() -> bool {
    wpcap_path().exists()
}

impl Npcap {
    pub fn load() -> Result<Arc<Self>> {
        let path = wpcap_path();
        if !path.exists() {
            bail!("Npcap is not installed (no {}). Get it from https://npcap.com", path.display());
        }
        // LOAD_WITH_ALTERED_SEARCH_PATH so wpcap.dll finds Packet.dll next to it.
        #[cfg(windows)]
        let lib: Library = unsafe {
            libloading::os::windows::Library::load_with_flags(&path, 0x0000_0008)
                .with_context(|| format!("loading {}", path.display()))?
                .into()
        };
        #[cfg(not(windows))]
        let lib = unsafe { Library::new(&path)? };
        Ok(Arc::new(Self { lib }))
    }

    fn sym<T: Copy>(&self, name: &[u8]) -> Result<T> {
        unsafe {
            let s: libloading::Symbol<T> = self.lib.get(name).map_err(|e| anyhow!("wpcap.dll: {e}"))?;
            Ok(*s)
        }
    }

    pub fn devices(&self) -> Result<Vec<Device>> {
        let find: FindAllDevs = self.sym(b"pcap_findalldevs\0")?;
        let free: FreeAllDevs = self.sym(b"pcap_freealldevs\0")?;
        let mut err = [0 as c_char; ERRBUF_SIZE];
        let mut list: *mut PcapIf = ptr::null_mut();
        if unsafe { find(&mut list, err.as_mut_ptr()) } != 0 {
            bail!("pcap_findalldevs: {}", unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy());
        }
        let mut out = Vec::new();
        let mut cur = list;
        while !cur.is_null() {
            let d = unsafe { &*cur };
            let text = |p: *mut c_char| if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() };
            let mut ipv4 = Vec::new();
            let mut a = d.addresses;
            while !a.is_null() {
                let addr = unsafe { &*a };
                if !addr.addr.is_null() {
                    let sa = unsafe { &*addr.addr };
                    if sa.family == AF_INET {
                        ipv4.push(Ipv4Addr::from(sa.addr));
                    }
                }
                a = addr.next;
            }
            out.push(Device { name: text(d.name), description: text(d.description), ipv4 });
            cur = d.next;
        }
        unsafe { free(list) };
        Ok(out)
    }

    /// Opens a device with a BPF filter. `timeout_ms` bounds how long `next` waits.
    pub fn open(self: &Arc<Self>, device: &str, filter: &str, timeout_ms: i32) -> Result<Capture> {
        let open_live: OpenLive = self.sym(b"pcap_open_live\0")?;
        let compile: Compile = self.sym(b"pcap_compile\0")?;
        let set_filter: SetFilter = self.sym(b"pcap_setfilter\0")?;
        let free_code: FreeCode = self.sym(b"pcap_freecode\0")?;
        let datalink: Datalink = self.sym(b"pcap_datalink\0")?;
        let get_err: GetErr = self.sym(b"pcap_geterr\0")?;
        let close: Close = self.sym(b"pcap_close\0")?;

        let dev = CString::new(device)?;
        let mut err = [0 as c_char; ERRBUF_SIZE];
        // Not promiscuous: only this machine's own traffic is wanted.
        let handle = unsafe { open_live(dev.as_ptr(), 65535, 0, timeout_ms, err.as_mut_ptr()) };
        if handle.is_null() {
            bail!("opening {device}: {}", unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy());
        }
        let mut cap = Capture {
            npcap: Arc::clone(self),
            handle,
            linktype: unsafe { datalink(handle) } as u16,
            next_ex: self.sym(b"pcap_next_ex\0")?,
            close,
            compile,
            set_filter,
            free_code,
            get_err,
        };
        cap.set_filter(filter)?;
        Ok(cap)
    }
}

pub struct Capture {
    #[allow(dead_code)]
    npcap: Arc<Npcap>, // keeps the dll loaded while the handle lives
    handle: *mut c_void,
    pub linktype: u16,
    next_ex: NextEx,
    close: Close,
    compile: Compile,
    set_filter: SetFilter,
    free_code: FreeCode,
    get_err: GetErr,
}

// The handle is only used from the thread that owns the Capture.
unsafe impl Send for Capture {}

pub enum Next {
    Frame { ts: f64, data: Vec<u8> },
    Timeout,
}

impl Capture {
    /// Sets the BPF filter (also on a running capture).
    pub fn set_filter(&mut self, filter: &str) -> Result<()> {
        let f = CString::new(filter)?;
        let mut prog = BpfProgram { len: 0, insns: ptr::null_mut() };
        unsafe {
            if (self.compile)(self.handle, &mut prog, f.as_ptr(), 1, 0xFFFF_FFFF) != 0 {
                bail!("bad capture filter {filter:?}: {}", CStr::from_ptr((self.get_err)(self.handle)).to_string_lossy());
            }
            let rc = (self.set_filter)(self.handle, &mut prog);
            (self.free_code)(&mut prog);
            if rc != 0 {
                bail!("setting capture filter: {}", CStr::from_ptr((self.get_err)(self.handle)).to_string_lossy());
            }
        }
        Ok(())
    }

    pub fn next(&mut self) -> Result<Next> {
        let mut hdr: *mut PktHdr = ptr::null_mut();
        let mut data: *const u8 = ptr::null();
        match unsafe { (self.next_ex)(self.handle, &mut hdr, &mut data) } {
            1 => {
                let h = unsafe { &*hdr };
                let bytes = unsafe { std::slice::from_raw_parts(data, h.caplen as usize) }.to_vec();
                Ok(Next::Frame { ts: h.ts.sec as u32 as f64 + h.ts.usec as f64 / 1e6, data: bytes })
            }
            0 => Ok(Next::Timeout),
            rc => bail!("capture stopped (pcap_next_ex = {rc})"),
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        unsafe { (self.close)(self.handle) };
    }
}
