//! 让表格的列宽跟着表格的实际宽度伸缩。
//!
//! 组件库的列宽是固定像素，表格比各列宽度之和更宽时右侧会留白（窗口最大化之后尤其明显）。
//! 这里给每列记一个"基准宽度"（也就是最小宽度）：
//!
//! - 表格更宽时，把多出来的宽度按基准宽度的比例分给各列，各列加起来正好等于表格宽度；
//! - 表格更窄时保持基准宽度，由表格自己横向滚动；
//! - 使用者拖动列边界之后，被拖的那一列保持拖出来的宽度，它的基准宽度跟着更新，
//!   其余各列按比例让出或补上宽度——之后窗口再变宽变窄，仍按新的基准宽度分配。
//!
//! 另外让表格在卡片底部按整行收口：表格容器的高度不是行高的整数倍时，最后一行会被切掉
//! 一截（员工档案页在 1366 × 768 下露出 19px 的半个字），看上去像被下面的说明文字压住了。
//! 做法是排版后量出容器的高度，把不足一行的那一小段算出来，作为容器的下内边距留白。

use std::cell::RefCell;
use std::collections::HashMap;

use gpui_kit::base::ElementExt as _;
use gpui_kit::component::table::{TableDelegate, TableState};
use gpui_kit::{
    App, Div, ElementId, Entity, InteractiveElement, Pixels, Stateful, Styled, div, px,
};

use crate::metrics::{HEADER_ROW_HEIGHT, ROW_HEIGHT};

/// 一列最窄多少，免得被拖得看不见。
pub(crate) const MIN_COLUMN_WIDTH: f32 = 48.;

/// 各列铺满表格时留出的余量（像素）。
///
/// 各列宽度加起来正好等于表格宽度时，表格引擎仍然会判定"可以横向滚动"一点点，底部出现一条
/// 拉满的横向滚动条（行数少的表尤其显眼，2026-12-19 在组织页的单位表、到期提醒表上看到）。
/// 这一点溢出来自引擎内部的累加，具体来源没有查清，只量到了大小：留 0.5px 时单位表好了、
/// 到期提醒表还在；留 2px 之后两处都不再出现。铺满时少分这 2px 肉眼看不出来：行底色和
/// 表头都是整行铺的，只是最右一列的文字离右边缘多 2px。以后再有表出现这种滚动条，先加大这里。
const FILL_SLACK: f32 = 2.;

thread_local! {
    /// 每张表最近一次排版时，容器底部不足一行的那一小段（表格实体编号 → 像素）。
    /// 画元素时读它来写下内边距；排版后再按量到的高度更新。
    static BOTTOM_TRIM: RefCell<HashMap<u64, f32>> = RefCell::new(HashMap::new());
}

/// 容器高 `height` 时，按"表头 + 整数行"收口后底部多出来的一小段。
fn bottom_trim(height: f32) -> f32 {
    let body = (height - f32::from(HEADER_ROW_HEIGHT)).max(0.);
    let row = f32::from(ROW_HEIGHT);
    (body - (body / row).floor() * row).max(0.)
}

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
        let fill = self.fill_width().unwrap_or_default();
        let extra = (fill - total_base).max(0.);

        // 表格没有被撑满时，列宽就是基准宽度；
        // 被撑满时，新宽度里有一部分是分到的多余宽度，要换算回去才能让这一列保持拖出来的宽度。
        let new_base = if extra > 0. {
            let rest = fill - dragged_width;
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

    /// 最近一次排版时各列可以铺满的宽度：表格的实际宽度去掉 [`FILL_SLACK`]；还没排过版时是 `None`。
    fn fill_width(&self) -> Option<f32> {
        self.table_width
            .map(|width| (f32::from(width) - FILL_SLACK).max(0.))
    }

    /// 按基准宽度和表格宽度算出各列宽度，返回和上一次相比是否有变化。
    fn layout(&mut self) -> bool {
        let Some(table_width) = self.fill_width() else {
            return false;
        };
        let Some(last) = self.base.len().checked_sub(1) else {
            return false;
        };
        let total_base: f32 = self.base.iter().sum();
        let extra = (table_width - total_base).max(0.);
        let mut used = 0f32;
        let next: Vec<Pixels> = self
            .base
            .iter()
            .enumerate()
            .map(|(ix, base)| {
                // 最后一列补掉舍入误差，各列加起来正好等于可以铺满的宽度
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
    let table_id = table.entity_id().as_u64();
    let trim = BOTTOM_TRIM
        .with(|trims| trims.borrow().get(&table_id).copied())
        .unwrap_or(0.);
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
        // 底部留出不足一行的那一小段，表格在整行处收口；留白透出卡片的底色
        .pb(px(trim))
        .on_prepaint(move |bounds, window, cx| {
            // 容器的高度不含下内边距的影响（高度由外层定），每帧按实量重算
            let trim = bottom_trim(f32::from(bounds.size.height));
            let trim_changed = BOTTOM_TRIM.with(|trims| {
                let mut trims = trims.borrow_mut();
                let old = trims.get(&table_id).copied();
                if old.is_none_or(|old| (old - trim).abs() > 0.5) {
                    trims.insert(table_id, trim);
                    true
                } else {
                    false
                }
            });
            let changed = after_layout(&table, bounds.size.width, cx);
            if changed || trim_changed {
                window.on_next_frame(move |_, cx| page.update(cx, |_, cx| cx.notify()));
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 容器高"表头 + 7 行 + 半行"时，底部留白正好是那半行；正好是整行时什么都不留。
    #[test]
    fn bottom_trim_is_the_part_of_a_row_that_does_not_fit() {
        let header = f32::from(HEADER_ROW_HEIGHT);
        let row = f32::from(ROW_HEIGHT);
        assert_eq!(bottom_trim(header + 7. * row + 19.), 19.);
        assert_eq!(bottom_trim(header + 8. * row), 0.);
        // 连表头都放不下时不留白（这种情况表格自己会滚动）
        assert_eq!(bottom_trim(20.), 0.);
    }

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
        // 多出来的宽度按 100 : 200 : 60 分给三列（铺满时留出 FILL_SLACK，见下）
        let fill = 540. - FILL_SLACK;
        for (width, base) in widths.iter().zip([100., 200., 60.]) {
            assert!(
                (f32::from(*width) - base * fill / 360.).abs() < 0.05,
                "{widths:?}"
            );
        }
    }

    #[test]
    fn filled_widths_add_up_to_the_table_width() {
        let mut widths = widths();
        for table_width in [362., 500., 777.5, 2000.] {
            widths.fit(px(table_width));
            let filled = current(&widths);
            // 铺满时留一丝余量（见 FILL_SLACK），各列合计比表格宽度少不到半像素
            let expected = table_width - FILL_SLACK;
            assert!(
                (total(&widths) - expected).abs() < 0.5,
                "表格宽 {table_width} 时各列合计应为 {expected}，实际 {filled:?}"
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
        // 使用者把第 1 列拖到 250，其余两列让出地方
        assert!(widths.resize_finished(&[px(250.), px(200.), px(90.)]));
        let filled = current(&widths);
        assert!((f32::from(filled[0]) - 250.).abs() < 0.05, "{filled:?}");
        assert!(
            (total(&widths) - (540. - FILL_SLACK)).abs() < 0.1,
            "{filled:?}"
        );
        // 其余两列按原来的比例（200 : 60）分剩下的宽度
        let rest = f32::from(filled[1]) + f32::from(filled[2]);
        assert!(
            (f32::from(filled[1]) / rest - 200. / 260.).abs() < 0.001,
            "{filled:?}"
        );

        // 之后窗口再变宽，第 1 列仍然按新的基准宽度参与分配
        assert!(widths.fit(px(1040.)));
        let filled = current(&widths);
        assert!(f32::from(filled[0]) > 250., "{filled:?}");
        assert!(
            (total(&widths) - (1040. - FILL_SLACK)).abs() < 0.1,
            "{filled:?}"
        );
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
        let fill = 600. - FILL_SLACK;
        for (width, base) in filled.iter().zip([140., 200., 60.]) {
            assert!(
                (f32::from(*width) - base * fill / 400.).abs() < 0.05,
                "{filled:?}"
            );
        }
    }

    #[test]
    fn a_report_without_any_change_is_ignored() {
        let mut widths = widths();
        assert!(widths.fit(px(540.)));
        // 表格报上来的就是现在各列的宽度：什么都不用改
        let unchanged = current(&widths);
        assert!(!widths.resize_finished(&unchanged));
        assert_eq!(current(&widths), unchanged);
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
            (total(&widths) - (540. - FILL_SLACK)).abs() < 0.1,
            "{:?}",
            current(&widths)
        );
    }
}
