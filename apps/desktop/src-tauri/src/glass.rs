//! The glass of macOS behind the page. The window is see-through there, with the
//! system's popover material at the back (`tauri.macos.conf.json`). Between that
//! material and the page this puts a wash of the window colour over the whole
//! window, and above the wash a pane of the system's Liquid Glass wherever the
//! page says one of its glass buttons is (`src/lib/glass.ts`). Liquid Glass is
//! of macOS 26 and later: before it, and on other systems, nothing is put
//! there, the page is told so, and it paints the wash and the buttons itself.

use serde::Deserialize;

/// A color as red, green, blue and alpha, each from 0 to 1, in sRGB.
type Rgba = [f64; 4];

/// One pane, in the window's points from its upper left corner (the page
/// has already multiplied out the text size).
#[derive(Deserialize)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub struct Pane {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    radius: f64,
    /// What the glass is colored toward, or none for clear glass.
    tint: Option<Rgba>,
}

#[derive(Deserialize)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub struct Layout {
    /// The wash: what is painted over the whole of the window's material, under the panes.
    ground: Option<Rgba>,
    panes: Vec<Pane>,
}

/// Where a pane starts in the view that it is in. The page counts down from the top; a view that is not flipped counts
/// up from the bottom, and there a pane keeps its distance from the lower edge while the window is resized.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn origin_y(pane: &Pane, height: f64, flipped: bool) -> f64 {
    if flipped {
        pane.y
    } else {
        height - pane.y - pane.height
    }
}

/// Whether the system has the glass. Without it nothing is done, and the page keeps its own wash and fills.
#[tauri::command]
pub fn glass_lay_out(window: tauri::WebviewWindow, layout: Layout) -> bool {
    #[cfg(target_os = "macos")]
    {
        if !mac::has_glass() {
            return false;
        }
        let target = window.clone();
        let asked = window.run_on_main_thread(move || {
            if let Ok(view) = target.ns_view() {
                mac::lay_out(view, &layout);
            }
        });
        asked.is_ok()
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (window, layout);
        false
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::{origin_y, Layout, Rgba};
    use objc2::encode::{Encode, Encoding};
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::{class, msg_send};
    use std::cell::RefCell;
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Point {
        x: f64,
        y: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Size {
        width: f64,
        height: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Rect {
        origin: Point,
        size: Size,
    }
    // SAFETY: the fields and the names of `CGPoint`, `CGSize` and `CGRect` in `CGGeometry.h`, on a 64-bit system.
    unsafe impl Encode for Point {
        const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
    }
    unsafe impl Encode for Size {
        const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
    }
    unsafe impl Encode for Rect {
        const ENCODING: Encoding = Encoding::Struct("CGRect", &[Point::ENCODING, Size::ENCODING]);
    }

    /// `NSWindowAbove` in `NSGraphics.h`.
    const ABOVE: isize = 1;
    /// `NSWindowBelow`.
    const BELOW: isize = -1;
    /// `NSViewWidthSizable | NSViewHeightSizable` in `NSView.h`.
    const FILLS: usize = 2 | 16;
    /// `NSBoxCustom` in `NSBox.h`.
    const CUSTOM_BOX: usize = 4;

    /// What this module has put in the window. Only the main thread has one.
    struct Shown {
        ground: Option<Retained<AnyObject>>,
        panes: Vec<Retained<AnyObject>>,
    }

    thread_local! {
        static SHOWN: RefCell<Shown> = const { RefCell::new(Shown { ground: None, panes: Vec::new() }) };
    }

    fn glass_class() -> Option<&'static AnyClass> {
        AnyClass::get(c"NSGlassEffectView")
    }

    pub fn has_glass() -> bool {
        // A debug build can be shown as it is on macOS before 26.
        if cfg!(debug_assertions) && std::env::var_os("POSTA_NO_LIQUID_GLASS").is_some() {
            return false;
        }
        glass_class().is_some()
    }

    unsafe fn color([red, green, blue, alpha]: Rgba) -> Retained<AnyObject> {
        msg_send![class!(NSColor), colorWithSRGBRed: red, green: green, blue: blue, alpha: alpha]
    }

    /// The material that Tauri put behind everything in the window, if it did.
    unsafe fn material(content: &AnyObject) -> Option<Retained<AnyObject>> {
        let views: Retained<AnyObject> = msg_send![content, subviews];
        let count: usize = msg_send![&*views, count];
        for index in 0..count {
            let view: Retained<AnyObject> = msg_send![&*views, objectAtIndex: index];
            let is_material: bool = msg_send![&*view, isKindOfClass: class!(NSVisualEffectView)];
            if is_material {
                return Some(view);
            }
        }
        None
    }

    /// Puts `view` in `content` just above `under`, or below everything.
    unsafe fn insert(content: &AnyObject, view: &AnyObject, under: Option<&AnyObject>) {
        let place = if under.is_some() { ABOVE } else { BELOW };
        let _: () = msg_send![content, addSubview: view, positioned: place, relativeTo: under];
    }

    /// On the main thread, with the content view of the window.
    pub fn lay_out(content: *mut c_void, layout: &Layout) {
        let Some(glass) = glass_class() else { return };
        if content.is_null() {
            return;
        }
        // SAFETY: `content` is the window's `NSView`, this is the main thread, and the methods have these types in
        // `NSView.h`, `NSBox.h`, `NSColor.h`, `NSArray.h` and `NSGlassEffectView.h`.
        unsafe {
            let content: &AnyObject = &*content.cast();
            let bounds: Rect = msg_send![content, bounds];
            let flipped: bool = msg_send![content, isFlipped];
            SHOWN.with_borrow_mut(|shown| {
                match (shown.ground.is_some(), layout.ground) {
                    (false, Some(_)) => {
                        let ground: Retained<AnyObject> = msg_send![class!(NSBox), new];
                        let _: () = msg_send![&*ground, setBoxType: CUSTOM_BOX];
                        let _: () = msg_send![&*ground, setTitlePosition: 0usize];
                        let _: () = msg_send![&*ground, setBorderWidth: 0.0f64];
                        let _: () = msg_send![&*ground, setAutoresizingMask: FILLS];
                        insert(content, &ground, material(content).as_deref());
                        shown.ground = Some(ground);
                    }
                    (true, None) => {
                        if let Some(ground) = shown.ground.take() {
                            let _: () = msg_send![&*ground, removeFromSuperview];
                        }
                    }
                    _ => {}
                }
                if let (Some(ground), Some(fill)) = (&shown.ground, layout.ground) {
                    let _: () = msg_send![&**ground, setFrame: bounds];
                    let _: () = msg_send![&**ground, setFillColor: &*color(fill)];
                }

                while shown.panes.len() > layout.panes.len() {
                    if let Some(pane) = shown.panes.pop() {
                        let _: () = msg_send![&*pane, removeFromSuperview];
                    }
                }
                while shown.panes.len() < layout.panes.len() {
                    let pane: Retained<AnyObject> = msg_send![glass, new];
                    // Above the wash, and under the page.
                    let under = match shown.panes.last().or(shown.ground.as_ref()) {
                        Some(view) => Some(view.clone()),
                        None => material(content),
                    };
                    insert(content, &pane, under.as_deref());
                    shown.panes.push(pane);
                }
                for (view, pane) in shown.panes.iter().zip(&layout.panes) {
                    let origin = Point {
                        x: pane.x,
                        y: origin_y(pane, bounds.size.height, flipped),
                    };
                    let size = Size {
                        width: pane.width,
                        height: pane.height,
                    };
                    let _: () = msg_send![&**view, setFrame: Rect { origin, size }];
                    let _: () = msg_send![&**view, setCornerRadius: pane.radius];
                    let tint = pane.tint.map(|tint| color(tint));
                    let _: () = msg_send![&**view, setTintColor: tint.as_deref()];
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{origin_y, Layout};
    use serde_json::json;

    /// What `src/lib/glass.ts` sends: its tests have the same layout.
    #[test]
    fn a_layout_is_read_as_the_page_sends_it() {
        let layout: Layout = serde_json::from_value(json!({
            "ground": [0.9, 0.9, 0.9, 0.75],
            "panes": [
                { "x": 8, "y": 752, "width": 40, "height": 40, "radius": 20, "tint": null },
                { "x": 232, "y": 752, "width": 40, "height": 40, "radius": 20, "tint": [0.8, 0.2, 0.2, 1] },
            ],
        }))
        .unwrap();
        assert_eq!(layout.ground, Some([0.9, 0.9, 0.9, 0.75]));
        assert_eq!(layout.panes.len(), 2);
        assert_eq!(layout.panes[0].tint, None);
        assert_eq!(layout.panes[1].tint, Some([0.8, 0.2, 0.2, 1.0]));
        assert_eq!((layout.panes[1].x, layout.panes[1].radius), (232.0, 20.0));
    }

    /// The page may have no wash to tell: the color could not be read.
    #[test]
    fn a_layout_without_a_wash_is_read() {
        let layout: Layout =
            serde_json::from_value(json!({ "ground": null, "panes": [] })).unwrap();
        assert!(layout.ground.is_none() && layout.panes.is_empty());
    }

    #[test]
    fn a_pane_is_counted_from_the_lower_edge_in_a_view_that_is_not_flipped() {
        let layout: Layout = serde_json::from_value(json!({
            "ground": null,
            "panes": [{ "x": 8, "y": 752, "width": 40, "height": 40, "radius": 20, "tint": null }],
        }))
        .unwrap();
        assert_eq!(origin_y(&layout.panes[0], 800.0, false), 8.0);
        assert_eq!(origin_y(&layout.panes[0], 800.0, true), 752.0);
    }

    /// Tauri merges the macOS file over the common one, and an array there
    /// replaces the whole array: the macOS window has to repeat every key.
    #[test]
    fn the_macos_window_is_the_common_one_plus_its_own_keys() {
        let window = |text: &str| -> serde_json::Map<String, serde_json::Value> {
            let config: serde_json::Value = serde_json::from_str(text).unwrap();
            config["app"]["windows"][0].as_object().unwrap().clone()
        };
        let common = window(include_str!("../tauri.conf.json"));
        let mut mac = window(include_str!("../tauri.macos.conf.json"));
        assert_eq!(mac.remove("transparent"), Some(json!(true)));
        assert_eq!(
            mac.remove("windowEffects"),
            Some(json!({ "effects": ["popover"], "state": "active" }))
        );
        for key in ["titleBarStyle", "hiddenTitle", "trafficLightPosition"] {
            assert!(mac.remove(key).is_some(), "{key}");
        }
        assert_eq!(mac, common);
    }
}
