#![cfg(target_os = "macos")]
#![allow(unsafe_code)]

use objc2::rc::autoreleasepool;
use objc2::AllocAnyThread;
use objc2_app_kit::{NSAttributedStringAttachmentConveniences, NSImage, NSMenu, NSTextAttachment};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{
    NSAttributedString, NSData, NSMutableAttributedString, NSRunLoop, NSString,
};
use std::ffi::c_void;
use std::io::Cursor;

fn encode_png(rgba: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(Cursor::new(&mut out), width, height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().ok()?;
        writer.write_image_data(rgba).ok()?;
    }
    Some(out)
}

/// Sets an inline 18x18pt Retina RGBA icon + text via `NSMenuItem.attributedTitle` (`NSTextAttachment`).
/// Works reliably on all macOS versions including macOS 26/27 (Tahoe+), where `NSMenuItem.image`
/// on `Submenu` items in unbundled CLI `NSStatusItem` menus can be suppressed by AppKit.
pub fn set_submenu_inline_icon_title(
    ns_menu_ptr: *mut c_void,
    item_index: isize,
    rgba: &[u8],
    width: u32,
    height: u32,
    is_template: bool,
    title: &str,
) {
    if ns_menu_ptr.is_null() {
        return;
    }
    let Some(png_bytes) = encode_png(rgba, width, height) else {
        return;
    };

    autoreleasepool(|_| unsafe {
        let menu = &*(ns_menu_ptr as *const NSMenu);
        let Some(item) = menu.itemAtIndex(item_index) else {
            return;
        };

        let nsdata = NSData::with_bytes(&png_bytes);
        let Some(nsimage) = NSImage::initWithData(NSImage::alloc(), &nsdata) else {
            return;
        };
        nsimage.setSize(CGSize::new(18.0, 18.0));
        nsimage.setTemplate(is_template);

        let attachment = NSTextAttachment::new();
        attachment.setImage(Some(&nsimage));
        attachment.setBounds(CGRect::new(
            CGPoint::new(0.0, -3.5),
            CGSize::new(18.0, 18.0),
        ));

        let img_str = NSAttributedString::attributedStringWithAttachment(&attachment);
        let combined = NSMutableAttributedString::new();
        combined.appendAttributedString(&img_str);

        let label = NSString::from_str(&format!("  {title}"));
        let text_str = NSAttributedString::initWithString(NSAttributedString::alloc(), &label);
        combined.appendAttributedString(&text_str);

        item.setImage(None);
        item.setAttributedTitle(Some(&combined));
    });
}

/// Returns `true` while AppKit is actively tracking an open `NSMenu` / submenu
/// (`NSEventTrackingRunLoopMode`). Mutating `NSStatusItem` or `NSMenu` items while
/// tracking cancels menu tracking on macOS and forcibly closes the dropdown.
pub fn is_menu_tracking() -> bool {
    autoreleasepool(|_| {
        let run_loop = NSRunLoop::currentRunLoop();
        let Some(mode) = run_loop.currentMode() else {
            return false;
        };
        let s = mode.to_string();
        s != "kCFRunLoopDefaultMode" && s != "NSDefaultRunLoopMode"
    })
}

extern "C" {
    fn malloc_zone_pressure_relief(zone: *mut c_void, goal: usize) -> usize;
}

/// Ask macOS libmalloc to purge empty magazines back to the OS after large bursts
/// (such as report regeneration) so RSS does not stay artificially inflated.
pub fn trim_heap() {
    unsafe {
        let _ = malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
    }
}
