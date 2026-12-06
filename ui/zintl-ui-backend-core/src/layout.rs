//! Platform-neutral layout of rendered view snapshots.

use std::rc::Rc;

use zintl_ui_layout::{
    Axis, CrossAxisAlignment, LayoutDimension, LayoutError, LayoutStyle, LayoutTree,
    Rect as LayoutRect, Size,
};

/// A native view that receives frames computed by [`HostLayout`].
pub trait LayoutNative: Sized + 'static {
    type Error: From<LayoutError>;

    /// Measures a view whose style wraps, at `width` or at its natural width for `None`.
    ///
    /// Views that cannot measure themselves report no size, so they keep their minimum.
    fn measure_wrapping(&self, width: Option<f32>) -> Size {
        let _ = width;
        Size::default()
    }

    /// Applies a top-left `frame`; `parent_height` is `None` inside flipped parents.
    fn apply_frame(&self, frame: LayoutRect, parent_height: Option<f32>)
    -> Result<(), Self::Error>;

    /// Lays out children hosted in this view's own content area, such as
    /// scroll content or tab pages, after its frame was applied.
    fn layout_hosted(
        &self,
        frame: LayoutRect,
        hosted: &[LayoutSnapshot<Self>],
    ) -> Result<(), Self::Error> {
        let _ = (frame, hosted);
        Ok(())
    }
}

/// A view and the layout inputs of its subtree, detached from backend storage.
pub struct LayoutSnapshot<N> {
    pub style: LayoutStyle,
    pub native: Rc<N>,
    pub children: Vec<LayoutSnapshot<N>>,
    /// Children laid out inside the view's own content area.
    pub hosted: Vec<LayoutSnapshot<N>>,
}

impl<N: LayoutNative> LayoutSnapshot<N> {
    fn build(&self, layout: &mut LayoutTree) -> Result<BuiltLayout<'_, N>, N::Error> {
        let children = self
            .children
            .iter()
            .map(|child| child.build(layout))
            .collect::<Result<Vec<_>, _>>()?;
        let child_nodes = children
            .iter()
            .map(|child| child.layout)
            .collect::<Vec<_>>();
        let layout_id = if self.style.wraps && child_nodes.is_empty() {
            let native = self.native.clone();
            layout.create_wrapping_leaf(
                self.style,
                Rc::new(move |width| native.measure_wrapping(width)),
            )?
        } else {
            layout.create_node(self.style, &child_nodes)?
        };
        Ok(BuiltLayout {
            snapshot: self,
            layout: layout_id,
            children,
        })
    }

    /// Lays out this view's children inside a view that is sized externally.
    pub fn apply_as_root(&self, size: Size) -> Result<(), N::Error> {
        Self::apply_children(self.style, &self.children, size)
    }

    /// Lays out `children` of a container with `style` that is sized externally.
    pub fn apply_children(
        style: LayoutStyle,
        children: &[Self],
        size: Size,
    ) -> Result<(), N::Error> {
        let mut layout = LayoutTree::new();
        let built = children
            .iter()
            .map(|child| child.build(&mut layout))
            .collect::<Result<Vec<_>, _>>()?;
        let mut style = style;
        style.width = LayoutDimension::Points(size.width);
        style.height = LayoutDimension::Points(size.height);
        let child_nodes = built.iter().map(|child| child.layout).collect::<Vec<_>>();
        let root = layout.create_node(style, &child_nodes)?;
        layout.compute(root, size)?;
        for child in &built {
            child.apply(&mut layout, size, Some(size.height), 0.0)?;
        }
        Ok(())
    }
}

impl<N> Clone for LayoutSnapshot<N> {
    fn clone(&self) -> Self {
        Self {
            style: self.style,
            native: self.native.clone(),
            children: self.children.clone(),
            hosted: self.hosted.clone(),
        }
    }
}

struct BuiltLayout<'snapshot, N> {
    snapshot: &'snapshot LayoutSnapshot<N>,
    layout: zintl_ui_layout::NodeId,
    children: Vec<BuiltLayout<'snapshot, N>>,
}

impl<N: LayoutNative> BuiltLayout<'_, N> {
    /// Applies frames to this subtree, moving this view down by `offset_y`.
    ///
    /// Frames are cut to the parent's `bounds`, so content that does not fit
    /// is cut off instead of covering the views next to its parent. A cut
    /// view lays its children out again in the part that shows, so children
    /// that can shrink do so before any of them is cut.
    fn apply(
        &self,
        layout: &mut LayoutTree,
        bounds: Size,
        parent_height: Option<f32>,
        offset_y: f32,
    ) -> Result<(), N::Error> {
        let mut laid_out = layout.layout(self.layout)?;
        laid_out.y += offset_y;
        let frame = Self::clamp(laid_out, bounds);
        let native = &self.snapshot.native;
        native.apply_frame(frame, parent_height)?;
        let size = Size::new(frame.width, frame.height);
        let cut = laid_out.x < 0.0
            || laid_out.y < 0.0
            || laid_out.x + laid_out.width > bounds.width
            || laid_out.y + laid_out.height > bounds.height;
        // Children of a view with no area are cut to nothing anyway.
        if cut && !self.children.is_empty() && size.width > 0.0 && size.height > 0.0 {
            layout.compute_within(self.layout, size)?;
        }
        for child in &self.children {
            child.apply(layout, size, Some(frame.height), 0.0)?;
        }
        native.layout_hosted(frame, &self.snapshot.hosted)
    }

    /// Returns the part of `frame` inside a parent of size `bounds`.
    fn clamp(frame: LayoutRect, bounds: Size) -> LayoutRect {
        let x = frame.x.clamp(0.0, bounds.width);
        let y = frame.y.clamp(0.0, bounds.height);
        LayoutRect {
            x,
            y,
            width: (frame.x + frame.width).min(bounds.width).max(x) - x,
            height: (frame.y + frame.height).min(bounds.height).max(y) - y,
        }
    }
}

/// Lays out top-level views inside a window or popover content view.
pub struct HostLayout<N> {
    pub children: Vec<LayoutSnapshot<N>>,
    pub padding: f32,
}

impl<N> Default for HostLayout<N> {
    fn default() -> Self {
        Self {
            children: Vec::new(),
            padding: 0.0,
        }
    }
}

impl<N: LayoutNative> HostLayout<N> {
    /// Lays out the children to fill `size` below a `top_inset` covered by the title bar.
    ///
    /// Children fill the whole size when one of them ignores the safe area.
    pub fn layout(&self, size: Size, top_inset: f32) -> Result<(), N::Error> {
        let inset = if self
            .children
            .iter()
            .any(|child| child.style.ignores_safe_area)
        {
            0.0
        } else {
            top_inset.clamp(0.0, size.height)
        };
        let safe = Size::new(size.width, size.height - inset);
        let mut layout = LayoutTree::new();
        let (root, built) = Self::build(
            &self.children,
            self.padding,
            &mut layout,
            Some(safe.width),
            Some(safe.height),
            safe,
        )?;
        layout.compute_fitting(root, Some(safe.width), Some(safe.height))?;
        for child in &built {
            child.apply(&mut layout, size, Some(size.height), inset)?;
        }
        Ok(())
    }

    /// Measures the content when neither axis is constrained.
    pub fn fitting_size(&self) -> Result<Size, N::Error> {
        let mut layout = LayoutTree::new();
        let (root, _) = Self::build(
            &self.children,
            self.padding,
            &mut layout,
            None,
            None,
            Size::default(),
        )?;
        layout.compute_fitting(root, None, None)?;
        let frame = layout.layout(root)?;
        Ok(Size::new(frame.width, frame.height))
    }

    fn build<'snapshot>(
        children: &'snapshot [LayoutSnapshot<N>],
        padding: f32,
        layout: &mut LayoutTree,
        width: Option<f32>,
        height: Option<f32>,
        minimum: Size,
    ) -> Result<(zintl_ui_layout::NodeId, Vec<BuiltLayout<'snapshot, N>>), N::Error> {
        let built = children
            .iter()
            .map(|child| child.build(layout))
            .collect::<Result<Vec<_>, _>>()?;
        let mut style = LayoutStyle::stack(Axis::Vertical, 0.0);
        style.width = width.map_or(LayoutDimension::Auto, LayoutDimension::Points);
        style.height = height.map_or(LayoutDimension::Auto, LayoutDimension::Points);
        style.minimum_size = Some(minimum);
        style.padding = padding;
        style.cross_axis_alignment = CrossAxisAlignment::Start;
        let child_nodes = built.iter().map(|child| child.layout).collect::<Vec<_>>();
        let root = layout.create_node(style, &child_nodes)?;
        Ok((root, built))
    }

    /// Lays out `children` and returns the root size; `None` axes fit the content.
    pub fn place(
        children: &[LayoutSnapshot<N>],
        padding: f32,
        width: Option<f32>,
        height: Option<f32>,
        minimum: Size,
        parent_height: Option<f32>,
    ) -> Result<Size, N::Error> {
        let mut layout = LayoutTree::new();
        let (root, built) = Self::build(children, padding, &mut layout, width, height, minimum)?;
        layout.compute_fitting(root, width, height)?;
        let frame = layout.layout(root)?;
        let size = Size::new(frame.width, frame.height);
        for child in &built {
            child.apply(&mut layout, size, parent_height, 0.0)?;
        }
        Ok(size)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    /// Records the frame it receives.
    #[derive(Default)]
    struct Probe {
        frame: Cell<Option<LayoutRect>>,
    }

    impl LayoutNative for Probe {
        type Error = LayoutError;

        fn apply_frame(&self, frame: LayoutRect, _: Option<f32>) -> Result<(), LayoutError> {
            self.frame.set(Some(frame));
            Ok(())
        }
    }

    fn host(style: LayoutStyle) -> (HostLayout<Probe>, Rc<Probe>) {
        let probe = Rc::new(Probe::default());
        let snapshot = LayoutSnapshot {
            style,
            native: probe.clone(),
            children: Vec::new(),
            hosted: Vec::new(),
        };
        (
            HostLayout {
                children: vec![snapshot],
                padding: 0.0,
            },
            probe,
        )
    }

    #[test]
    fn content_starts_below_the_title_bar() {
        // Verifies top-level views fill the area below the title bar inset.
        let (host, probe) = host(LayoutStyle::fill(Size::new(0.0, 0.0)));
        host.layout(Size::new(400.0, 300.0), 28.0).unwrap();
        let frame = probe.frame.get().unwrap();
        assert_eq!((frame.y, frame.height), (28.0, 272.0));
    }

    #[test]
    fn ignoring_the_safe_area_fills_the_window() {
        // Verifies a top-level view that ignores the safe area extends under the title bar.
        let mut style = LayoutStyle::fill(Size::new(0.0, 0.0));
        style.ignores_safe_area = true;
        let (host, probe) = host(style);
        host.layout(Size::new(400.0, 300.0), 28.0).unwrap();
        let frame = probe.frame.get().unwrap();
        assert_eq!((frame.y, frame.height), (0.0, 300.0));
    }

    #[test]
    fn content_that_does_not_fit_is_cut_to_its_parent() {
        // Verifies a child wider and taller than its parent gets only the parent's area.
        let probe = Rc::new(Probe::default());
        let mut style = LayoutStyle::leaf(Size::new(300.0, 80.0));
        style.width = LayoutDimension::Points(300.0);
        let field = LayoutSnapshot {
            style,
            native: probe.clone(),
            children: Vec::new(),
            hosted: Vec::new(),
        };
        let mut pane_style = LayoutStyle::stack(Axis::Vertical, 0.0);
        pane_style.width = LayoutDimension::Points(200.0);
        pane_style.height = LayoutDimension::Points(50.0);
        let pane = LayoutSnapshot {
            style: pane_style,
            native: Rc::new(Probe::default()),
            children: vec![field],
            hosted: Vec::new(),
        };
        let host = HostLayout {
            children: vec![pane],
            padding: 0.0,
        };
        host.layout(Size::new(400.0, 300.0), 0.0).unwrap();
        let frame = probe.frame.get().unwrap();
        assert_eq!((frame.width, frame.height), (200.0, 50.0));
    }

    /// Returns a snapshot of a view with `children`, and the probe that records its frame.
    fn view(
        style: LayoutStyle,
        children: Vec<LayoutSnapshot<Probe>>,
    ) -> (LayoutSnapshot<Probe>, Rc<Probe>) {
        let probe = Rc::new(Probe::default());
        let snapshot = LayoutSnapshot {
            style,
            native: probe.clone(),
            children,
            hosted: Vec::new(),
        };
        (snapshot, probe)
    }

    #[test]
    fn cut_rows_keep_their_trailing_button() {
        // Verifies a row cut by an overflowing grid shrinks its growing field so its button keeps its width.
        let (label, _) = view(LayoutStyle::leaf(Size::new(84.0, 17.0)), Vec::new());
        let mut field_style = LayoutStyle::leaf(Size::new(100.0, 22.0));
        field_style.grow = 1.0;
        let (field, field_probe) = view(field_style, Vec::new());
        let (button, button_probe) = view(LayoutStyle::leaf(Size::new(24.0, 20.0)), Vec::new());
        let (row, _) = view(
            LayoutStyle::stack(Axis::Horizontal, 4.0),
            vec![field, button],
        );
        let (memo_label, _) = view(LayoutStyle::leaf(Size::new(30.0, 17.0)), Vec::new());
        // The memo field's minimum makes the grid wider than the pane.
        let (memo, _) = view(LayoutStyle::leaf(Size::new(200.0, 22.0)), Vec::new());
        let mut grid_style = LayoutStyle::stack(Axis::Vertical, 10.0);
        grid_style.arrangement = zintl_ui_layout::Arrangement::Grid { columns: 2 };
        let (grid, _) = view(grid_style, vec![label, row, memo_label, memo]);
        let mut form_style = LayoutStyle::stack(Axis::Vertical, 12.0);
        form_style.padding = 16.0;
        form_style.width = LayoutDimension::Percent(1.0);
        let (form, _) = view(form_style, vec![grid]);
        // Like a split view pane, which may be smaller than its content.
        let mut pane_style = LayoutStyle::stack(Axis::Vertical, 0.0);
        pane_style.minimum_size = Some(Size::new(0.0, 0.0));
        pane_style.width = LayoutDimension::Points(280.0);
        let (pane, _) = view(pane_style, vec![form]);
        let host = HostLayout {
            children: vec![pane],
            padding: 0.0,
        };

        host.layout(Size::new(280.0, 400.0), 0.0).unwrap();

        let field = field_probe.frame.get().unwrap();
        let button = button_probe.frame.get().unwrap();
        assert_eq!(button.width, 24.0, "field {field:?} button {button:?}");
        assert!(
            button.x >= field.x + field.width,
            "field {field:?} button {button:?}"
        );
        assert!(field.width >= 100.0, "field {field:?}");
    }

    #[test]
    fn views_below_the_bottom_edge_get_no_height() {
        // Verifies a view entirely outside its parent is collapsed at the parent's edge.
        let frame = BuiltLayout::<Probe>::clamp(
            LayoutRect {
                x: 10.0,
                y: 120.0,
                width: 50.0,
                height: 20.0,
            },
            Size::new(100.0, 100.0),
        );
        assert_eq!(
            frame,
            LayoutRect {
                x: 10.0,
                y: 100.0,
                width: 50.0,
                height: 0.0,
            }
        );
    }
}
