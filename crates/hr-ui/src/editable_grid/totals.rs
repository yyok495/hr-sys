//! 合计行：画在可编辑表格下面单独一行，每一格和上面的列对齐。
//!
//! 不做成表格的最后一行：组件库的 `frozen_rows` 只能冻结最前面的若干行，钉不到底部。要让每一格和上面的列
//! 对齐，小验证踩到三处（`docs/phase2-dev/grid-spike.md` 第五节），这里照做：
//! 1. 像素偏移从 `TableState` 公开的 `horizontal_scroll_handle` 拿（向左滚是负数）；
//! 2. 半露的列不画合计，而且每格按自己的起点绝对定位——靠"挨着排 + 整体左移"定位的话，被过滤的格会让
//!    后面的格跟着左移；
//! 3. 偏移自己夹一道：组件库要到滚动容器排版时才把超界的偏移夹回来，而且不通知；合计行在页面的渲染里
//!    先画，不夹的话会按超界的偏移画出一行空的、之后没人再触发重画。

use gpui_kit::base::ElementExt as _;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ElementId, Entity, InteractiveElement, IntoElement, ParentElement, Pixels,
    Styled, div, px,
};

use crate::metrics::ROW_HEIGHT;

use super::EditableGrid;

/// 合计行里的一格：第几列、文字、要不要用红字。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TotalCell {
    /// 第几列（从 0 数，按列声明的顺序）。
    pub col: usize,
    /// 显示的文字，页面排好交进来。
    pub text: String,
    /// 用红字画（实发为负这类要紧的数）。
    pub danger: bool,
}

/// 画合计行要的表格几何。组件在渲染时从自己身上量好交进来：渲染中这个实体正被更新，读不得。
pub(super) struct TotalsGeometry {
    pub prefix: String,
    /// 固定在左边的列数。
    pub fixed: usize,
    pub column_count: usize,
    /// 向左滚过去了多少像素（正数；组件库的偏移向左滚是负数，这里翻过来好算）。
    pub scrolled: Pixels,
    /// 最多能滚多少像素（上一帧排版记下的）。
    pub max_scrolled: Pixels,
    pub widths: Vec<Pixels>,
    /// 各列是不是右对齐。
    pub rights: Vec<bool>,
    /// 合计行滚动视口的宽度：排版之后才知道，首帧之前是 0（这时全画）。
    pub viewport: Pixels,
}

/// 画一行合计：组件在渲染时把它放在表格的正下方（见 [`super::EditableGrid`] 的 `render`）。
///
/// 左边的固定列不跟着滚，右边按表格的横向滚动偏移平移，所以每一格都和上面的列对得上。
/// 这一行的元素编号是"前缀-totals"，合计格是"前缀-合计-列号"。视口宽度在排版之后才知道，
/// 变了要让组件下一帧重画（排版中发的重画请求不起作用）。
pub(super) fn totals_row(
    grid: &Entity<EditableGrid>,
    geometry: TotalsGeometry,
    cells: &[TotalCell],
    cx: &App,
) -> AnyElement {
    let theme = cx.theme().clone();
    let TotalsGeometry {
        prefix,
        fixed,
        column_count,
        scrolled,
        max_scrolled,
        widths,
        rights,
        viewport,
    } = geometry;
    // 组件库要到滚动容器排版时才把超界的偏移夹回来，而且不通知：合计行在组件的渲染里先画，
    // 自己先夹一道，免得按超界的偏移画出一行空的、之后没人再触发重画
    let offset = scrolled.min(max_scrolled);
    let viewport = f32::from(viewport);
    let total_of = |col: usize| cells.iter().find(|cell| cell.col == col);
    let make = |col: usize, left: Option<Pixels>, total: Option<&TotalCell>| {
        div()
            .id(ElementId::from(format!("{prefix}-total-{col}")))
            .test_support()
            .w(widths[col])
            .h_full()
            .px_2()
            .flex()
            .items_center()
            .whitespace_nowrap()
            .when(rights[col], |cell| cell.justify_end())
            .when(total.is_some_and(|total| total.danger), |cell| {
                cell.text_color(theme.danger)
            })
            .when_some(left, |cell, left| cell.absolute().left(left))
            .when(left.is_none(), |cell| cell.flex_shrink_0())
            .child(total.map(|total| total.text.clone()).unwrap_or_default())
    };

    // 固定列的合计格挨着排
    let fixed_cells: Vec<AnyElement> = (0..fixed)
        .map(|col| make(col, None, total_of(col)).into_any_element())
        .collect();
    // 滚动列在视口里的起点：从固定列的右边缘起算，再减去滚过去的距离（滚出左边的列起点是负数）
    let mut left = -f32::from(offset);
    let scrolling_cells: Vec<AnyElement> = (fixed..column_count)
        .filter_map(|col| {
            let start = left;
            let width = f32::from(widths[col]);
            left += width;
            let whole = viewport <= 0. || (start >= 0. && start + width <= viewport);
            // 半露的列不画合计：表格可视区的右边常落在某一列中间，合计的数字比单元格里的长，会露出半个数字的开头
            if !whole {
                return None;
            }
            Some(make(col, Some(px(start)), total_of(col)).into_any_element())
        })
        .collect();

    let notified = grid.clone();
    h_flex()
        .id(ElementId::from(format!("{prefix}-totals")))
        .test_support()
        .flex_shrink_0()
        .w_full()
        .h(ROW_HEIGHT)
        .border_t_1()
        .border_color(theme.border)
        .font_semibold()
        .children(fixed_cells)
        .child(
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_hidden()
                .on_prepaint(move |bounds, window, cx| {
                    let changed =
                        notified.update(cx, |grid, _| grid.note_totals_viewport(bounds.size.width));
                    if changed {
                        let notified = notified.clone();
                        window.on_next_frame(move |_, cx| notified.update(cx, |_, cx| cx.notify()));
                    }
                })
                .children(scrolling_cells),
        )
        .into_any_element()
}
