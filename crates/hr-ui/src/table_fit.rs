//! 让表格的列宽跟着表格的实际宽度伸缩。
//!
//! 组件库的列宽是固定像素，表格比各列宽度之和更宽时右侧会留白（窗口最大化之后尤其明显）。
//! 这里给每列记一个"基准宽度"（也就是最小宽度）：
//!
//! - 表格更宽时，把多出来的宽度按基准宽度的比例分给各列，各列加起来正好等于表格宽度；
//! - 表格更窄时保持基准宽度，由表格自己横向滚动；
//! - 使用者拖动列边界之后，被拖的那一列保持拖出来的宽度，它的基准宽度跟着更新，
//!   其余各列按比例让出或补上宽度——之后窗口再变宽变窄，仍按新的基准宽度分配。

use gpui_kit::base::ElementExt as _;
use gpui_kit::component::table::{TableDelegate, TableState};
use gpui_kit::{
    App, Div, ElementId, Entity, InteractiveElement, Pixels, Stateful, Styled, div, px,
};

/// 一列最窄多少，免得被拖得看不见。
pub(crate) const MIN_COLUMN_WIDTH: f32 = 48.;

/// 表格最后一列后面的占位元素，交给 [`TableDelegate::render_last_empty_col`]。
///
/// 组件库默认在这里留 12px 空隙；各列已经按表格的实际宽度分好了，再留空隙就会多出 12px 的横向滚动。
pub(crate) fn trailing_column() -> Div {
    div().h_full().flex_shrink_0()
}

/// 一张表各列的宽度分配。
#[derive(Debug, Clone)]
pub(crate) struct ColumnWidths {
    /// 各列的基准宽度（最小宽度）。
    base: Vec<f32>,
    /// 各列当前的宽度。
    current: Vec<Pixels>,
    /// 最近一次排版时表格的宽度；还没排过版时是 `None`。
    table_width: Option<Pixels>,
}

impl ColumnWidths {
    /// `base` 是各列的基准宽度，顺序与列一致。
    pub(crate) fn new(base: impl IntoIterator<Item = Pixels>) -> Self {
        let current: Vec<Pixels> = base.into_iter().collect();
        Self {
            base: current.iter().map(|width| f32::from(*width)).collect(),
            current,
            table_width: None,
        }
    }

    /// 第 `ix` 列现在该有多宽，用在交给组件库的列定义里。
    pub(crate) fn get(&self, ix: usize) -> Pixels {
        self.current[ix]
    }

    /// 各列的基准宽度，顺序与列一致。
    pub(crate) fn base_widths(&self) -> &[f32] {
        &self.base
    }

    /// 表格的实际宽度变了之后调用，返回列宽是否有变化（有变化才需要让表格重读列定义）。
    pub(crate) fn fit(&mut self, table_width: Pixels) -> bool {
        self.table_width = Some(table_width);
        self.layout()
    }

    /// 使用者拖完列边界之后调用，`dragged` 是表格报上来的各列新宽度。返回列宽是否因此又变了。
    pub(crate) fn resize_finished(&mut self, dragged: &[Pixels]) -> bool {
        // 被拖的是宽度变了的那一列
        let Some(ix) = (0..self.current.len()).find(|&ix| {
            dragged
                .get(ix)
                .is_some_and(|width| (f32::from(*width) - f32::from(self.current[ix])).abs() > 0.5)
        }) else {
            return false;
        };
        let dragged_width = f32::from(dragged[ix]);
        let old_base = self.base[ix];
        let total_base: f32 = self.base.iter().sum();
        let extra = self
            .table_width
            .map_or(0., |width| (f32::from(width) - total_base).max(0.));

        // 表格没有被撑满时，列宽就是基准宽度；
        // 被撑满时，新宽度里有一部分是分到的多余宽度，要换算回去才能让这一列保持拖出来的宽度。
        let new_base = if extra > 0. {
            let table_width = f32::from(self.table_width.unwrap_or_default());
            let rest = table_width - dragged_width;
            if rest > 1. {
                dragged_width * (total_base - old_base) / rest
            } else {
                (dragged_width - extra * old_base / total_base).max(0.)
            }
        } else {
            dragged_width
        };
        self.base[ix] = new_base.max(MIN_COLUMN_WIDTH);

        self.current = dragged[..self.current.len()].to_vec();
        self.layout()
    }

    /// 按基准宽度和表格宽度算出各列宽度，返回和上一次相比是否有变化。
    fn layout(&mut self) -> bool {
        let Some(table_width) = self.table_width else {
            return false;
        };
        let Some(last) = self.base.len().checked_sub(1) else {
            return false;
        };
        let table_width = f32::from(table_width);
        let total_base: f32 = self.base.iter().sum();
        let extra = (table_width - total_base).max(0.);
        let mut used = 0f32;
        let next: Vec<Pixels> = self
            .base
            .iter()
            .enumerate()
            .map(|(ix, base)| {
                // 最后一列补掉舍入误差，各列加起来正好等于表格宽度
                let width = if ix == last {
                    (table_width - used).max(*base)
                } else {
                    base + extra * base / total_base
                };
                used += width;
                px(width)
            })
            .collect();
        let changed = next
            .iter()
            .zip(&self.current)
            .any(|(new, old)| (f32::from(*new) - f32::from(*old)).abs() > 0.5);
        if changed {
            self.current = next;
        }
        changed
    }
}

/// 表格委托把自己的列宽分配交出来，让下面三个共用动作能改到它。
pub(crate) trait FitsColumns: TableDelegate {
    fn column_widths(&mut self) -> &mut ColumnWidths;
}

/// 表格排版完成后调用：按表格的实际宽度重排列宽，返回列宽是否变了。
///
/// 排版过程中发出的重画请求会被丢弃，调用方要留到下一帧再让页面重画（见 [`host`]）。
fn after_layout<D: FitsColumns>(
    table: &Entity<TableState<D>>,
    table_width: Pixels,
    cx: &mut App,
) -> bool {
    table.update(cx, |table, cx| {
        if table.delegate_mut().column_widths().fit(table_width) {
            table.refresh(cx);
            true
        } else {
            false
        }
    })
}

/// 使用者拖完列边界后调用：记住新的宽度，其余各列相应让位，并让表格重画。
pub(crate) fn after_column_resize<D: FitsColumns>(
    table: &Entity<TableState<D>>,
    dragged: &[Pixels],
    cx: &mut App,
) {
    table.update(cx, |table, cx| {
        if table
            .delegate_mut()
            .column_widths()
            .resize_finished(dragged)
        {
            table.refresh(cx);
            cx.notify();
        }
    });
}

/// 表格外面那一层容器。
///
/// 表格的实际宽度会变（窗口最大化、还原、拖动侧栏），每次排版后把宽度报回去重排列宽；
/// 列宽变了就安排下一帧重画所在的页面。
///
/// 这一层的高度必须跟着所在的容器走：直接放进纵向布局的容器里时靠 `flex_1`；被套在一个
/// 定了高度的块容器里时（组织页的单位表）靠 `h_full`。`div()` 默认是块布局，块容器里的
/// `flex_1` 不起作用，少了 `h_full` 表格就只剩表头那么高，数据行一条也画不出来。
pub(crate) fn host<D: FitsColumns, P: 'static>(
    table: &Entity<TableState<D>>,
    page: &Entity<P>,
) -> Stateful<Div> {
    let table = table.clone();
    let page = page.clone();
    div()
        // 组件库把表格根节点的编号写死成 "table"（见 DataTable::render），同屏放两张表
        // 就会撞号：无障碍激活时（中文输入法这类客户端接入就会）调试版直接崩溃，
        // 发布版把后面的表整张从无障碍树里丢掉。给这层容器一个带表格实体编号的
        // 唯一编号，表与表的完整路径就不再相同。
        .id(ElementId::from(format!(
            "table-fit-{}",
            table.entity_id().as_u64()
        )))
        .flex_1()
        .min_h_0()
        .h_full()
        .on_prepaint(move |bounds, window, cx| {
            let changed = after_layout(&table, bounds.size.width, cx);
            if changed {
                window.on_next_frame(move |_, cx| page.update(cx, |_, cx| cx.notify()));
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 三列，基准宽度 100 / 200 / 60，合计 360。
    fn widths() -> ColumnWidths {
        ColumnWidths::new([px(100.), px(200.), px(60.)])
    }

    fn current(widths: &ColumnWidths) -> Vec<Pixels> {
        (0..3).map(|ix| widths.get(ix)).collect()
    }

    fn total(widths: &ColumnWidths) -> f32 {
        current(widths).iter().map(|width| f32::from(*width)).sum()
    }

    #[test]
    fn before_layout_the_base_widths_are_used() {
        let widths = widths();
        assert_eq!(current(&widths), vec![px(100.), px(200.), px(60.)]);
    }

    #[test]
    fn narrower_table_keeps_the_base_widths() {
        let mut widths = widths();
        assert!(!widths.fit(px(300.)));
        assert_eq!(current(&widths), vec![px(100.), px(200.), px(60.)]);
    }

    #[test]
    fn wider_table_spreads_the_extra_width_in_proportion() {
        let mut widths = widths();
        assert!(widths.fit(px(540.)));
        let widths = current(&widths);
        assert!((f32::from(widths[0]) - 150.).abs() < 0.01, "{widths:?}");
        assert!((f32::from(widths[1]) - 300.).abs() < 0.01, "{widths:?}");
        assert!((f32::from(widths[2]) - 90.).abs() < 0.01, "{widths:?}");
    }

    #[test]
    fn filled_widths_add_up_to_the_table_width() {
        let mut widths = widths();
        for table_width in [360., 361., 500., 777.5, 2000.] {
            widths.fit(px(table_width));
            let filled = current(&widths);
            assert!(
                (total(&widths) - table_width).abs() < 0.5,
                "表格宽 {table_width} 时各列合计应为 {table_width}，实际 {filled:?}"
            );
            for (width, base) in filled.iter().zip([100., 200., 60.]) {
                assert!(f32::from(*width) + 0.01 >= base, "{filled:?}");
            }
        }
    }

    #[test]
    fn fitting_twice_at_the_same_width_reports_no_change() {
        let mut widths = widths();
        assert!(widths.fit(px(800.)));
        assert!(!widths.fit(px(800.)));
    }

    #[test]
    fn narrowing_back_returns_to_the_base_widths() {
        let mut widths = widths();
        assert!(widths.fit(px(900.)));
        assert!(widths.fit(px(360.)));
        assert_eq!(current(&widths), vec![px(100.), px(200.), px(60.)]);
    }

    #[test]
    fn dragged_column_keeps_its_width_and_the_others_give_way() {
        let mut widths = widths();
        assert!(widths.fit(px(540.)));
        // 使用者把第 1 列从 150 拖到 250，第 2 列被挤到 200
        assert!(widths.resize_finished(&[px(250.), px(200.), px(90.)]));
        let filled = current(&widths);
        assert!((f32::from(filled[0]) - 250.).abs() < 0.01, "{filled:?}");
        assert!((total(&widths) - 540.).abs() < 0.5, "{filled:?}");
        // 其余两列按原来的比例分担让出来的 50：300 : 90
        let given_1 = 300. - f32::from(filled[1]);
        let given_2 = 90. - f32::from(filled[2]);
        assert!(given_1 > 0. && given_2 > 0., "{filled:?}");
        assert!((given_1 / given_2 - 300. / 90.).abs() < 0.05, "{filled:?}");

        // 之后窗口再变宽，第 1 列仍然按新的基准宽度参与分配
        assert!(widths.fit(px(1040.)));
        let filled = current(&widths);
        assert!(f32::from(filled[0]) > 250., "{filled:?}");
        assert!((total(&widths) - 1040.).abs() < 0.5, "{filled:?}");
    }

    #[test]
    fn dragging_while_the_table_scrolls_sets_the_base_width_directly() {
        let mut widths = widths();
        assert!(!widths.fit(px(300.)));
        // 表格在横向滚动时拖列，列宽当场就是拖出来的宽度，不需要再调整
        assert!(!widths.resize_finished(&[px(140.), px(200.), px(60.)]));
        // 之后表格变宽，第 1 列按新的基准宽度 140 参与分配
        assert!(widths.fit(px(600.)));
        let filled = current(&widths);
        assert!((f32::from(filled[0]) - 210.).abs() < 0.01, "{filled:?}");
        assert!((f32::from(filled[1]) - 300.).abs() < 0.01, "{filled:?}");
        assert!((f32::from(filled[2]) - 90.).abs() < 0.01, "{filled:?}");
    }

    #[test]
    fn a_report_without_any_change_is_ignored() {
        let mut widths = widths();
        assert!(widths.fit(px(540.)));
        assert!(!widths.resize_finished(&[px(150.), px(300.), px(90.)]));
    }

    #[test]
    fn a_column_cannot_be_dragged_out_of_sight() {
        let mut widths = widths();
        assert!(widths.fit(px(540.)));
        assert!(widths.resize_finished(&[px(4.), px(446.), px(90.)]));
        assert!(
            f32::from(widths.get(0)) >= MIN_COLUMN_WIDTH - 0.01,
            "{:?}",
            current(&widths)
        );
        assert!(
            (total(&widths) - 540.).abs() < 0.5,
            "{:?}",
            current(&widths)
        );
    }
}
