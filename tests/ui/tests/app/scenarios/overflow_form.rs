use zintl_ui_desktop::*;

/// A form in a split view pane narrower than the form's minimum: a memo field's
/// 200-point minimum makes the grid overflow, and the amount row holds a growing
/// field and a calculator button.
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
        let form = VStack::new(list![
            Grid::new([
                GridRow::new(list![
                    Text::new("Amount"),
                    HStack::new(list![
                        TextField::new()
                            .id("amount-field")
                            .minimum_size(Size::new(100.0, 0.0))
                            .grow(),
                        Self::calculator("amount-button"),
                    ])
                    .spacing(4.0),
                ]),
                GridRow::new(list![
                    Text::new("Memo"),
                    TextField::new()
                        .id("memo-field")
                        .minimum_size(Size::new(200.0, 0.0)),
                ]),
            ])
            .spacing(10.0),
            HStack::new(list![
                TextField::new()
                    .id("titled-field")
                    .minimum_size(Size::new(100.0, 0.0))
                    .grow(),
                Button::new("Calculator").id("titled-button"),
            ])
            .spacing(4.0),
        ])
        .spacing(12.0)
        .padding(16.0)
        .fill_width()
        .grow();
        Window::new("Zintl Overflow Form UI Test")
            .size(Size::new(800.0, 300.0))
            .id("main-window")
            .content(
                SplitView::horizontal(Text::new("List").fill_width(), form)
                    .position(520.0)
                    .fill_width()
                    .grow(),
            )
    }
}
