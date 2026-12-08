use zintl_ui_desktop::*;

use crate::launch::LaunchOptions;

/// A bound horizontal split limited to 120...300 points whose first pane holds wrapping text,
/// and a vertical split that starts clamped.
///
/// The `ZINTL_UI_TEST_SPLIT_WIDTH` launch variable sets the bound Store's starting value.
pub struct MainView {
    initial_width: f32,
    width: Store<f32>,
}

impl MainView {
    pub fn new(options: &LaunchOptions) -> Self {
        let number = |name| options.variable(name).and_then(|value| value.parse().ok());
        Self {
            initial_width: number("ZINTL_UI_TEST_SPLIT_WIDTH").unwrap_or(200.0),
            width: Store::default(),
        }
    }
}

impl View for MainView {
    type Output = RenderNode;

    fn init(&mut self, cx: &mut Context<'_>) {
        self.width = cx.store(self.initial_width);
    }

    fn render(&self, cx: &mut Context<'_>) -> impl IntoElement<Output = RenderNode> {
        let width = self.width;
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
                    ])
                    .spacing(8.0),
                    SplitView::horizontal(sidebar, detail)
                        .range(120.0..=300.0)
                        .bind(width),
                ])
                .spacing(8.0)
                .fill_width()
                .grow(),
            )
    }
}
