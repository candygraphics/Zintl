use zintl_ui_desktop::*;

use crate::launch::LaunchOptions;

/// A bound horizontal split limited to 120...300 points whose first pane holds wrapping text,
/// and a vertical split that starts clamped.
///
/// Launch variables change the horizontal split: `ZINTL_UI_TEST_SPLIT_WIDTH` sets the
/// bound Store's starting value, `ZINTL_UI_TEST_SPLIT_MAX` the end of its range, and
/// `ZINTL_UI_TEST_SPLIT_AUTOSAVE` the name it saves its position under.
pub struct MainView {
    initial_width: f32,
    max_width: f32,
    autosave: Option<String>,
    width: Store<f32>,
    /// How many drags ended, and the size the last one reported.
    resize_ends: Store<(u32, f32)>,
}

impl MainView {
    pub fn new(options: &LaunchOptions) -> Self {
        let number = |name| options.variable(name).and_then(|value| value.parse().ok());
        Self {
            initial_width: number("ZINTL_UI_TEST_SPLIT_WIDTH").unwrap_or(200.0),
            max_width: number("ZINTL_UI_TEST_SPLIT_MAX").unwrap_or(300.0),
            autosave: options.variable("ZINTL_UI_TEST_SPLIT_AUTOSAVE"),
            width: Store::default(),
            resize_ends: Store::default(),
        }
    }
}

impl View for MainView {
    type Output = RenderNode;

    fn init(&mut self, cx: &mut Context<'_>) {
        self.width = cx.store(self.initial_width);
        self.resize_ends = cx.store((0, 0.0));
    }

    fn render(&self, cx: &mut Context<'_>) -> impl IntoElement<Output = RenderNode> {
        let (width, resize_ends) = (self.width, self.resize_ends);
        // The vertical split asks for 20 points but its range starts at 60.
        let detail = SplitView::vertical(
            Text::new("Top").id("top-pane").fill_width(),
            Text::new("Bottom").id("bottom-pane").fill_width(),
        )
        .position(20.0)
        .range(60.0..=200.0);
        // The long text wraps to the pane's width instead of running under the divider.
        let sidebar = VStack::new(list![
            Text::new("Sidebar").id("first-pane"),
            Text::new(
                "This sentence is much longer than the sidebar is wide, so it has to wrap onto several lines.",
            )
            .id("long-text")
            .fill_width(),
        ])
        .spacing(4.0)
        .fill_width();
        let mut split = SplitView::horizontal(sidebar, detail)
            .range(120.0..=self.max_width)
            .bind(width)
            .on_resize_end(move |cx, size| {
                cx.update(resize_ends, |(count, last)| {
                    *count += 1;
                    *last = size;
                });
            });
        if let Some(name) = &self.autosave {
            split = split.autosave(name.clone());
        }
        Window::new("Zintl Split View UI Test").size(Size::new(640.0, 420.0))
            .id("main-window")
            .content(
                VStack::new(list![
                    HStack::new(list![
                        Button::new("Reset width").id("reset-width").on_click(move |cx| {
                            cx.update(width, |width| *width = 150.0);
                        }),
                        // 900 points is past the end of the range.
                        Button::new("Widen past range").id("widen-past-range").on_click(move |cx| {
                            cx.update(width, |width| *width = 900.0);
                        }),
                        cx.watch(width, |width| Text::new(format!("Width: {width:.0}")).id("width-value")),
                        cx.watch(resize_ends, |(count, last)| {
                            Text::new(format!("Resize ends: {count} at {last:.0}")).id("resize-end-value")
                        }),
                    ])
                    .spacing(8.0),
                    split,
                ])
                .spacing(8.0)
                .fill_width()
                .grow(),
            )
    }
}
