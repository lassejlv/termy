//! test_suppressing_gr_command_responses, test_load_images, test_load_png,
//! test_load_png_simple, test_gr_operations_with_numbers and test_graphics_quota_enforcement.

use super::*;

/// Kitty's `pl`: `i=1` unless the keys name an image.
fn pl(k: &mut Kitty, keys: &str, payload: &[u8]) -> Option<String> {
    let named = keys
        .split(',')
        .any(|kv| kv.starts_with("i=") || kv.starts_with("I="));
    let keys = if named {
        keys.to_string()
    } else {
        format!("{keys},i=1")
    };
    k.msg(&keys, payload)
}

/// Kitty's `sl`: loads and checks the stored pixels.
fn sl(k: &mut Kitty, keys: &str, payload: &[u8], expect: &[u8]) {
    assert_eq!(pl(k, keys, payload).as_deref(), Some("OK"), "{keys}");
    assert_eq!(k.image(1).pixels(), expect, "{keys}");
}

#[test]
fn suppressing_responses() {
    let mut k = Kitty::new();
    assert_eq!(
        pl(&mut k, "s=10,v=10,q=1", b"abcd").as_deref(),
        Some("ENODATA:Insufficient image data: 4 < 400")
    );
    assert_eq!(pl(&mut k, "s=10,v=10,q=2", b"abcd"), None);
    assert_eq!(pl(&mut k, "s=1,v=1,a=q,q=1", b"abcd"), None);
    assert_eq!(pl(&mut k, "s=2,v=2,m=1,q=1", b"abcd"), None);
    assert_eq!(pl(&mut k, "m=1", b"efgh"), None);
    assert_eq!(pl(&mut k, "m=1", b"ijkl"), None);
    assert_eq!(pl(&mut k, "m=0", b"mnop"), None);
    assert_eq!(pl(&mut k, "s=2,v=2,m=1,q=1", b"abcd"), None);
    assert_eq!(
        pl(&mut k, "m=0", b"mnop").as_deref(),
        Some("ENODATA:Insufficient image data: 8 < 16")
    );
    assert_eq!(pl(&mut k, "s=2,v=2,m=1,q=2", b"abcd"), None);
    assert_eq!(pl(&mut k, "m=0", b"mnop"), None);

    let mut k = Kitty::new();
    let two = [b'2'; 12];
    assert_eq!(k.li("", None).unwrap().code, "ENOENT");
    assert_eq!(k.li("q=2", None), None);
    assert_eq!(k.li("a=t,q=1", None), None);
    assert_eq!(k.li("z=77,m=1,q=1", Some(&two)), None);
    assert_eq!(k.li("m=1", Some(&two)), None);
    assert_eq!(k.li("", Some(&two)), None);
    assert_eq!(k.li("z=77,m=1,q=1", Some(&two)), None);
    assert_eq!(k.li("", Some(&two)).unwrap().code, "ENODATA");
    assert_eq!(k.li("z=77,m=1,q=2", Some(&two)), None);
    assert_eq!(k.li("", Some(&two)), None);
}

#[test]
fn load_images() {
    let mut k = Kitty::new();
    assert_eq!(pl(&mut k, "s=1,v=1,a=q", b"abcd").as_deref(), Some("OK"));
    assert_eq!(k.count(), 0);
    sl(&mut k, "s=1,v=1,f=32", b"abcd", b"abcd");
    sl(&mut k, "s=1,v=1,f=24", b"abc", &rgba(b"abc"));

    assert_eq!(pl(&mut k, "s=2,v=2,m=1", b"abcd"), None);
    assert_eq!(pl(&mut k, "m=1", b"efgh"), None);
    assert_eq!(pl(&mut k, "m=1", b"ijkl"), None);
    assert_eq!(pl(&mut k, "m=0", b"mnop").as_deref(), Some("OK"));
    assert_eq!(k.image(1).pixels(), b"abcdefghijklmnop");

    // A delete command drops a transfer in progress.
    assert_eq!(pl(&mut k, "s=2,v=2,m=1", b"abcd"), None);
    assert_eq!(pl(&mut k, "m=1", b"efgh"), None);
    k.raw("a=d", b"");
    assert_eq!(pl(&mut k, "s=2,v=2,m=1", b"abcd"), None);
    assert_eq!(pl(&mut k, "m=1", b"efgh"), None);
    assert_eq!(pl(&mut k, "m=1", b"ijkl"), None);
    assert_eq!(pl(&mut k, "m=0", b"1234").as_deref(), Some("OK"));
    assert_eq!(k.image(1).pixels(), b"abcdefghijkl1234");

    let random = block(32 * 1024);
    sl(&mut k, "s=1024,v=8", &random, &random);
    let compressed = include_bytes!("../../../tests/data/images/block.zlib");
    sl(&mut k, "s=1024,v=8,o=z", compressed, &random);
    let half = compressed.len() / 2;
    assert_eq!(pl(&mut k, "s=1024,v=8,o=z,m=1", &compressed[..half]), None);
    assert_eq!(
        pl(&mut k, "m=0", &compressed[half..]).as_deref(),
        Some("OK")
    );
    assert_eq!(k.image(1).pixels(), random);
}

#[cfg(unix)]
#[test]
fn load_images_from_files() {
    let mut k = Kitty::new();
    let random = block(32 * 1024);
    let compressed = include_bytes!("../../../tests/data/images/block.zlib");
    let dir = std::env::temp_dir();
    for (prefix, deleted) in [("tty-graphics-protocol-", true), ("", false)] {
        let path = dir.join(format!("{prefix}termy-load-{}", std::process::id()));
        std::fs::write(&path, &random).unwrap();
        let name = path.as_os_str().as_encoded_bytes();
        sl(&mut k, "s=1024,v=8,t=f", name, &random);
        assert!(path.exists());
        std::fs::write(&path, compressed).unwrap();
        sl(&mut k, "s=1024,v=8,t=t,o=z", name, &random);
        assert_eq!(path.exists(), !deleted, "{prefix}");
        let _ = std::fs::remove_file(&path);
    }

    let name = format!("/termy-test-{}", std::process::id());
    shm_write(&name, &random);
    sl(&mut k, "s=1024,v=8,t=s", name.as_bytes(), &random);
    assert_eq!(
        pl(&mut k, "s=1024,v=8,t=s", name.as_bytes())
            .unwrap()
            .split(':')
            .next(),
        Some("EBADF"),
        "the object was unlinked"
    );
}

/// Creates a POSIX shared memory object holding `data`, the way kitty's `shm_write` does
/// (macOS objects can only be written through a mapping).
#[cfg(unix)]
fn shm_write(name: &str, data: &[u8]) {
    use std::ffi::{CString, c_void};
    use std::os::raw::{c_char, c_int};
    unsafe extern "C" {
        #[cfg(target_vendor = "apple")]
        fn shm_open(name: *const c_char, oflag: c_int, ...) -> c_int;
        #[cfg(not(target_vendor = "apple"))]
        fn shm_open(name: *const c_char, oflag: c_int, mode: u32) -> c_int;
        fn ftruncate(fd: c_int, len: i64) -> c_int;
        fn mmap(a: *mut c_void, l: usize, p: c_int, f: c_int, fd: c_int, o: i64) -> *mut c_void;
        fn munmap(addr: *mut c_void, len: usize) -> c_int;
        fn close(fd: c_int) -> c_int;
    }
    #[cfg(target_vendor = "apple")]
    const CREATE: c_int = 0x0200 | 2;
    #[cfg(not(target_vendor = "apple"))]
    const CREATE: c_int = 0o100 | 2;
    let c = CString::new(name).unwrap();
    // SAFETY: plain libc calls on a fresh object; every result is checked.
    unsafe {
        #[cfg(target_vendor = "apple")]
        let fd = shm_open(c.as_ptr(), CREATE, 0o600 as c_int);
        #[cfg(not(target_vendor = "apple"))]
        let fd = shm_open(c.as_ptr(), CREATE, 0o600);
        assert!(fd >= 0);
        assert_eq!(ftruncate(fd, data.len() as i64), 0);
        let addr = mmap(std::ptr::null_mut(), data.len(), 3, 1, fd, 0);
        assert_ne!(addr as isize, -1);
        std::ptr::copy_nonoverlapping(data.as_ptr(), addr as *mut u8, data.len());
        munmap(addr, data.len());
        close(fd);
    }
}

#[test]
fn load_png() {
    // Every color type, depth, interlacing, tRNS and gAMA, with the RGBA kitty's decoder gives.
    let field = |b: &'static [u8]| {
        let n = u32::from_le_bytes(b[..4].try_into().unwrap()) as usize;
        b[4..].split_at(n)
    };
    let mut blob: &'static [u8] = include_bytes!("../../../tests/data/images/png-fixtures.bin");
    let mut k = Kitty::new();
    let mut cases = 0;
    while let Some((&len, rest)) = blob.split_first() {
        let (name, rest) = rest.split_at(len as usize);
        let name = std::str::from_utf8(name).unwrap();
        let (png, rest) = field(rest);
        let (expect, rest) = field(rest);
        blob = rest;
        assert_eq!(pl(&mut k, "f=100", png).as_deref(), Some("OK"), "{name}");
        assert_eq!(k.image(1).pixels(), expect, "{name}");
        cases += 1;
    }
    assert_eq!(cases, 35);
    let bad = pl(&mut k, "f=100,S=20", &[b'a'; 20]).unwrap();
    assert_eq!(bad.split(':').next(), Some("EBADPNG"));
}

#[test]
fn load_png_simple() {
    let png = crate::base64::decode(
        b"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+P+/HgAFhAJ/wlseKgAAAABJRU5ErkJggg==",
    )
    .unwrap();
    let mut k = Kitty::new();
    sl(&mut k, "f=100", &png, &[0x00, 0xff, 0xff, 0x7f]);
    assert_eq!(
        pl(&mut k, "f=100", b"dsfsdfsfsfd")
            .unwrap()
            .split(':')
            .next(),
        Some("EBADPNG")
    );
}

#[test]
fn operations_with_numbers() {
    let mut k = Kitty::new();
    let li = |k: &mut Kitty, keys: &str, payload: &[u8]| k.ids(keys, payload);
    let ok = |keys: &str| Some(("OK".to_string(), keys.to_string()));
    assert_eq!(
        li(&mut k, "s=1,v=1,f=24,I=1,i=3", b"abc").unwrap().0,
        "EINVAL"
    );
    assert_eq!(li(&mut k, "s=1,v=1,f=24,I=1", b"abc"), ok("i=1,I=1"));
    let img = k.g.store.get(k.by_number(1).unwrap()).unwrap();
    assert_eq!((img.client_number, img.client_id), (1, 1));
    assert_eq!(li(&mut k, "s=1,v=1,f=24,I=1", b"abc"), ok("i=2,I=1"));
    let img = k.g.store.get(k.by_number(1).unwrap()).unwrap();
    assert_eq!((img.client_number, img.client_id), (1, 2));
    assert_eq!(li(&mut k, "s=1,v=1,f=24,I=1", b"abc"), ok("i=3,I=1"));
    assert_eq!(li(&mut k, "s=1,v=1,f=24,i=5", b"abc"), ok("i=5"));
    assert_eq!(li(&mut k, "s=1,v=1,f=24,I=3", b"abc"), ok("i=4,I=3"));

    assert_eq!(li(&mut k, "s=2,v=2,m=1,I=93", b"abcd"), None);
    assert_eq!(li(&mut k, "m=1", b"efgh"), None);
    assert_eq!(li(&mut k, "m=1", b"ijkx"), None);
    assert_eq!(li(&mut k, "m=0", b"mnop"), ok("i=6,I=93"));
    let img = k.g.store.get(k.by_number(93).unwrap()).unwrap();
    assert_eq!(img.pixels(), b"abcdefghijkxmnop");
    assert_eq!(img.client_id, 6);

    assert_eq!(li(&mut k, "a=p,c=2,r=2,I=93", b""), ok("i=6,I=93"));
    assert_eq!(li(&mut k, "a=p,c=2,r=2,I=94", b"").unwrap().0, "ENOENT");

    let count = k.count();
    for i in 1..=5 {
        k.raw(&format!("a=p,i={i}"), b"");
    }
    k.raw("a=d,d=N,I=94", b"");
    assert_eq!(k.count(), count);
    k.raw("a=d,d=N,I=93", b"");
    assert_eq!(k.count(), count - 1);
    k.raw("a=d,d=N,I=1", b"");
    assert_eq!(k.count(), count - 2);
    li(&mut k, "s=1,v=1,f=24,I=1117", b"abc");
    let first = k.by_number(1117).unwrap();
    li(&mut k, "s=1,v=1,f=24,I=1117", b"abc");
    let second = k.by_number(1117).unwrap();
    assert_ne!(first, second);
    let count = k.count();
    k.raw("a=d,d=N,I=1117", b"");
    assert_eq!(k.by_number(1117), Some(first));
    assert_eq!(k.count(), count - 1);
}

#[test]
fn quota_enforcement() {
    // Kitty's quota is two 4x3 RGB images (72 bytes), with frames allowed five times that;
    // here one budget holds pixels and frames alike, so it is sized in RGBA images.
    let mut k = Kitty::with_limit(2 * cost(4, 3));
    let code =
        |k: &mut Kitty, over: &str, payload: Option<&[u8]>| k.li(over, payload).unwrap().code;
    assert_eq!(code(&mut k, "a=T", None), "OK");
    assert_eq!(code(&mut k, "a=T,i=2", None), "OK");
    assert_eq!(k.used(), 2 * cost(4, 3));
    assert_eq!(k.count(), 2);
    assert_eq!(code(&mut k, "a=T,i=3", None), "OK");
    assert_eq!(k.used(), 2 * cost(4, 3));
    assert_eq!(k.count(), 2);
    // A new frame evicts other images first, then fails once the image alone fills the budget.
    let room = cost(4, 3) / (4 * 3 * 4 + size_of::<crate::image::store::Frame>());
    for i in 0..room {
        let frame = [b'0' + i as u8; 36];
        assert_eq!(code(&mut k, "i=2", Some(&frame)), "OK", "frame {i}");
    }
    assert_eq!(code(&mut k, "i=2", Some(&[b'x'; 36])), "ENOSPC");
    assert_eq!(k.count(), 1);
    // Editing a frame takes no more memory, so it never hits the quota.
    assert_eq!(code(&mut k, "i=2,r=2,s=2,v=2", Some(&[b'4'; 12])), "OK");
}
