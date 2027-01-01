//! macOS'ta büyük bellek parçalarını doğrudan sistemden alır, bırakılınca hemen geri verir.
//!
//! macOS'un `malloc`u bırakılan parçaları yeniden kullanmak üzere elinde tutuyor ve istenince de
//! vermiyor. Kapakları açıp küçültürken kısa süreliğine alınan parçalar yüzünden uygulama,
//! kullandığının iki katından fazla yer kaplıyordu.

use std::alloc::{GlobalAlloc, Layout, System};
use std::ptr;

pub struct Pages;

/// Bundan küçükler `malloc`a gider; sistemden sayfa istemek onlar için pahalı kaçar.
const LARGE: usize = 64 * 1024;
/// `mmap`in her Mac'te uyduğu en küçük hizalama.
const ALIGN: usize = 4096;

fn is_large(layout: Layout) -> bool {
    layout.size() >= LARGE && layout.align() <= ALIGN
}

fn map(size: usize) -> *mut u8 {
    let access = libc::PROT_READ | libc::PROT_WRITE;
    // SAFETY: yeni, kimsenin kullanmadığı bir yer isteniyor.
    let start = unsafe { libc::mmap(ptr::null_mut(), size, access, libc::MAP_PRIVATE | libc::MAP_ANON, -1, 0) };
    if start == libc::MAP_FAILED { ptr::null_mut() } else { start.cast() }
}

// SAFETY: bir parçanın nereden alındığı yalnızca `Layout`una bağlı ve `Layout` bırakılırken aynen
// geri geliyor; yani her parça alındığı yere dönüyor.
unsafe impl GlobalAlloc for Pages {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if is_large(layout) { map(layout.size()) } else { unsafe { System.alloc(layout) } }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // Sistemden gelen sayfalar zaten sıfır.
        if is_large(layout) { map(layout.size()) } else { unsafe { System.alloc_zeroed(layout) } }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        if is_large(layout) {
            unsafe { libc::munmap(at.cast(), layout.size()) };
        } else {
            unsafe { System.dealloc(at, layout) };
        }
    }

    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // SAFETY: çağıran `size`ın bu hizalamayla geçerli olduğuna söz veriyor.
        let new = unsafe { Layout::from_size_align_unchecked(size, layout.align()) };
        if !is_large(layout) && !is_large(new) {
            return unsafe { System.realloc(at, layout, size) };
        }
        let to = unsafe { self.alloc(new) };
        if !to.is_null() {
            unsafe {
                ptr::copy_nonoverlapping(at, to, layout.size().min(size));
                self.dealloc(at, layout);
            }
        }
        to
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contents_survive_growing_and_shrinking() {
        let mut bytes = (0..1000u32).map(|i| i as u8).collect::<Vec<_>>();
        let first = bytes.clone();
        for size in [LARGE - 1, LARGE, LARGE * 5 + 3, LARGE, LARGE - 1, 1000] {
            bytes.resize(size, 7);
            bytes.shrink_to_fit();
            assert_eq!(bytes[..1000], first);
            assert!(bytes[1000..].iter().all(|byte| *byte == 7));
        }
        assert!(vec![0u8; LARGE * 3].iter().all(|byte| *byte == 0));
    }
}
