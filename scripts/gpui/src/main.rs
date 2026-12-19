use gpui::{
    App, Bounds, Context, Focusable, ListAlignment, ListOffset, ListState, NativeView, Role,
    Window, WindowBounds, WindowOptions, div, list, prelude::*, px, rgb, size,
};
use std::{cell::Cell, ffi::c_void, ptr::NonNull, rc::Rc, time::Duration};

unsafe extern "C" {
    fn probe_view(browser: i32) -> *mut c_void;
    fn probe_type() -> i32;
    fn probe_appkit();
    fn probe_check() -> i32;
}

struct Probe {
    page: NativeView,
    input: NativeView,
    rows: ListState,
    rendered: Rc<Cell<usize>>,
    stream: String,
}

impl Render for Probe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let count = self.rendered.clone();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0xfefefe))
            .text_color(rgb(0x333333))
            .child(
                div()
                    .id("probe")
                    .role(Role::Heading)
                    .aria_label("Helix fixture")
                    .child(self.stream.clone()),
            )
            .child(
                list(self.rows.clone(), move |ix, _, _| {
                    count.set(count.get() + 1);
                    div()
                        .h(px(26. + 12. * (ix % 3) as f32))
                        .child(format!("Row {ix}"))
                        .into_any()
                })
                .flex_1(),
            )
            .child(div().h(px(70.)).child(self.page.clone()))
            .child(div().h(px(70.)).child(self.input.clone()))
    }
}

impl Probe {
    fn tick(&mut self, step: usize, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        // Both native views are retained by this entity and accessed on the main thread.
        match step {
            0 => {
                window.focus(&self.input.focus_handle(cx), cx);
                println!("Text replacement {}", unsafe { probe_type() });
            }
            1 => self.rows.scroll_to(ListOffset {
                item_ix: 50_000,
                offset_in_item: px(0.),
            }),
            3 => {
                let heading = window
                    .debug_a11y_tree_json()
                    .is_some_and(|tree| tree.contains("Helix fixture"));
                println!(
                    "AccessKit active {}, heading {heading}",
                    window.is_a11y_active()
                );
                println!("Native check {}", unsafe { probe_check() });
            }
            _ => {}
        }
        let first = self.rows.logical_scroll_top().item_ix;
        println!(
            "Tick {step}, first row {first}, render callbacks {}",
            self.rendered.replace(0)
        );
        self.stream.push_str(text);
        window.refresh();
        cx.notify();
    }
}

fn main() {
    if std::env::args().any(|s| s == "--appkit") {
        // Enter the same process-local AppKit fixture without a GPUI window.
        unsafe { probe_appkit() };
        return;
    }
    gpui_platform::application().run(|app: &mut App| {
        let bounds = Bounds::centered(None, size(px(430.), px(430.)), app);
        let window = app.open_window(
            WindowOptions {
                focus: true,
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, app| {
                app.new(|cx| {
                    window.set_window_title("Helix GPUI check");
                    // The bridge creates fresh detached views on the main thread.
                    let mut native = |kind| unsafe {
                        NativeView::new(NonNull::new(probe_view(kind)).unwrap(), window, cx)
                            .unwrap()
                    };
                    Probe {
                        page: native(1),
                        input: native(0),
                        rows: ListState::new(100_000, ListAlignment::Top, px(90.)),
                        rendered: Rc::new(Cell::new(0)),
                        stream: String::new(),
                    }
                })
            },
        );
        app.spawn(async move |cx| {
            let window = window.await.expect("GPUI window");
            cx.update(|app| app.activate(true));
            for (step, text) in ["Helix", " streaming", " fixture", " complete"]
                .iter()
                .enumerate()
            {
                cx.background_executor()
                    .timer(Duration::from_millis(450))
                    .await;
                let frame =
                    window.update(cx, |probe, window, cx| probe.tick(step, text, window, cx));
                if frame.is_err() {
                    break;
                }
            }
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            cx.update(|app| app.quit());
        })
        .detach();
    });
}
