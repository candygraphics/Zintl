use zintl_ui_desktop::*;

/// Rows and a grid in a 150-point split view pane, each with a field that
/// takes the remaining width and a trailing button.
pub struct MainView;

impl MainView {
    /// Returns the calculator button whose ID is `id`.
    fn calculator(id: &str) -> Button {
        Button::icon("plus.forwardslash.minus", "Calculator")
            .style(ButtonStyle::Borderless)
            .minimum_size(Size::new(24.0, 0.0))
            .id(id)
    }
}

impl View for MainView {
    type Output = RenderNode;

    fn render(&self, _cx: &mut Context<'_>) -> impl IntoElement<Output = RenderNode> {
        Window::new("Zintl Narrow Row UI Test")
            .size(Size::new(400.0, 300.0))
            .id("main-window")
            .content(
                SplitView::horizontal(
                    VStack::new(list![
                        HStack::new(list![
                            TextField::new()
                                .id("grow-field")
                                .minimum_size(Size::new(100.0, 0.0))
                                .grow(),
                            Self::calculator("grow-button"),
                        ])
                        .spacing(4.0),
                        HStack::new(list![
                            TextField::new()
                                .id("fill-field")
                                .minimum_size(Size::new(100.0, 0.0))
                                .fill_width(),
                            Self::calculator("fill-button"),
                        ])
                        .spacing(4.0),
                        HStack::new(list![
                            TextField::new()
                                .id("titled-field")
                                .minimum_size(Size::new(60.0, 0.0))
                                .grow(),
                            Button::new("Calculator").id("titled-button"),
                        ])
                        .spacing(4.0),
                        Grid::new([GridRow::new(list![
                            TextField::new()
                                .id("grid-field")
                                .minimum_size(Size::new(100.0, 0.0))
                                .fill_width(),
                            Self::calculator("grid-button"),
                        ])])
                        .spacing(4.0),
                    ])
                    .spacing(12.0)
                    .fill_width(),
                    Text::new("Detail").fill_width(),
                )
                .position(150.0)
                .fill_width()
                .grow(),
            )
    }
}
