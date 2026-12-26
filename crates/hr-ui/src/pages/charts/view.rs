//! "分析图表"页的绘制：筛选卡片、三组图表卡片、每张图的配置。
//!
//! 图表元素自己不量内容高度（铺满父容器），所以每张图都放进一个显式高度的容器里；
//! 无头测试找不到图表本身（它没登记进测试登记表），找的是这些带编号的外层容器。
//!
//! 金额怎么写（2026-12-27 评审后）：逐月工资几十万，纵轴原来写 300,000 这种长数、柱顶又没有数字。
//! 现在柱顶和条尾都标数，1 万元以上写成"29.7万"；纵轴最大刻度到 5 万元以上时同样用"万"。
//! 文字全部按整数"分"算（[`compact_money`]），浮点只出现在把组件给的刻度值换回"分"的那一行。

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::chart::{BarChart, PieChart};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::plot::shape::BarAlignment;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::Select;
use gpui_kit::{
    AnyElement, App, Context, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement,
    Render, Styled, TestSupportExt, Window, div, px,
};

use hr_domain::money::{format_cents, group_thousands};

use crate::metrics::CONTROL_HEIGHT;
use crate::support::month_control;
use crate::widgets;

use super::{CHARTS, ChartData, ChartKind, ChartPoint, ChartSpec, ChartsPage, Group};

/// 一张图容器的高：图表铺满父容器，容器不给高度就会缩没。
const CHART_HEIGHT: gpui_kit::Pixels = px(260.);
/// 每张卡片的最小宽度：1366 宽下一行放两张的底线，窗口更窄时折到下一行。
const CARD_MIN_WIDTH: gpui_kit::Pixels = px(460.);
/// 数值轴的刻度数（任务书定的"约 4 格"）。
const TICK_COUNT: usize = 4;
/// 组织范围下拉的宽。
const DEPARTMENT_WIDTH: gpui_kit::Pixels = px(280.);
/// 人员范围下拉的宽。
const SCOPE_WIDTH: gpui_kit::Pixels = px(220.);
/// 起止月份栏的宽（"YYYY-MM" 加年历按钮，和工资及社保报表页一致）。
const MONTH_WIDTH: gpui_kit::Pixels = px(140.);
/// 竖向柱状图最多给这么多根柱子标柱顶数字（再多就挤在一起，如两年的逐月图）。
const MAX_LABELLED_BARS: usize = 12;
/// 1 万元（"分"）。到这个数的金额写成"29.7万"。
const WAN_CENTS: i64 = 1_000_000;
/// 纵轴最大刻度到 5 万元（"分"）以上时，刻度也改用"万"。
const WAN_AXIS_CENTS: i64 = 5_000_000;

impl Render for ChartsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("charts-page")
            .test_support()
            .v_flex()
            .size_full()
            .child(widgets::page_header(
                "分析图表",
                "人员结构，以及一段期间里工资、社保公积金的分布与走势；口径和「工资及社保报表」相同。",
                cx,
            ))
            .child(self.render_filter_card(cx))
            .child(self.render_scroll_area(cx))
    }
}

impl ChartsPage {
    /// 筛选卡片：不滚动。条件一变就重算（各控件的事件订阅在构造时挂好）。
    fn render_filter_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut card = widgets::card(cx).flex_shrink_0().child(
            div()
                .h_flex()
                .items_end()
                .gap_4()
                .flex_wrap()
                .px_4()
                .pt_4()
                .pb_2()
                .child(widgets::field(
                    "起始月份",
                    // 年月栏要给定宽：不给的话输入框缩成一个小方块，看不出是哪个月（真实窗口截图）
                    div()
                        .w(MONTH_WIDTH)
                        .child(month_control("charts-from", &self.from, false, cx)),
                    cx,
                ))
                .child(widgets::field(
                    "结束月份",
                    div()
                        .w(MONTH_WIDTH)
                        .child(month_control("charts-to", &self.to, false, cx)),
                    cx,
                ))
                .child(widgets::field(
                    "组织范围",
                    div().w(DEPARTMENT_WIDTH).child(
                        Select::new(&self.department)
                            .id("charts-department")
                            .h(CONTROL_HEIGHT),
                    ),
                    cx,
                ))
                .child(widgets::field(
                    "人员范围",
                    div()
                        .w(SCOPE_WIDTH)
                        .child(self.scope.control("charts-scope")),
                    cx,
                ))
                .child(
                    div().h_flex().items_center().h(CONTROL_HEIGHT).child(
                        Checkbox::new("charts-closed-only")
                            .label("只看已封账的月份")
                            .checked(self.closed_only)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.closed_only = *checked;
                                this.recompute(cx);
                            })),
                    ),
                ),
        );
        // 期间说明：哪段期间、含不含编辑中的月份、组织范围
        card = card.child(
            div()
                .id("charts-summary")
                .test_support()
                .h_flex()
                .px_4()
                .pb_3()
                .flex_shrink_0()
                .child(
                    div()
                        .min_w_0()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(self.summary.clone()),
                ),
        );
        // 起始晚于结束这类问题：红色说明条（工资、社保两组随之改成空状态）
        if let Some(problem) = &self.problem {
            card = card.child(
                div()
                    .id("charts-error")
                    .test_support()
                    .mx_4()
                    .mb_3()
                    .flex_shrink_0()
                    .child(Alert::error("charts-error-inner", problem.clone())),
            );
        }
        card.into_any_element()
    }

    /// 三组图表的滚动区：整页滚动（照参保信息页的写法），登记编号在定高的外层容器上。
    fn render_scroll_area(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("charts-scroll")
            .test_support()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .v_flex()
                    .gap_4()
                    .size_full()
                    .child(self.render_group(Group::Headcount, cx))
                    .child(self.render_group(Group::Pay, cx))
                    .child(self.render_group(Group::Social, cx))
                    .overflow_y_scrollbar(),
            )
            .into_any_element()
    }

    /// 一个分组：小标题 + 卡片一行两张（窗口窄时自动变一张一行）。
    fn render_group(&self, group: Group, cx: &App) -> AnyElement {
        let specs: Vec<&ChartSpec> = CHARTS.iter().filter(|spec| spec.group == group).collect();
        let mut rows = Vec::new();
        for pair in specs.chunks(2) {
            let mut row = div().h_flex().items_start().gap_4().flex_wrap();
            for spec in pair {
                row = row.child(self.render_chart_card(spec, cx));
            }
            rows.push(row);
        }
        div()
            .v_flex()
            .flex_shrink_0()
            .child(widgets::section_title(group.title(), cx))
            .children(rows)
            .into_any_element()
    }

    /// 一张图的卡片：标题行、图表容器、说明行（合计 + 补充说明，如缺的月份、编辑中的月份）；
    /// 没数据时容器换成一句灰色说明，不留 260px 的空白。
    fn render_chart_card(&self, spec: &ChartSpec, cx: &App) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let mut card =
            widgets::card(cx)
                .flex_1()
                .min_w(CARD_MIN_WIDTH)
                .child(widgets::card_header(
                    spec.title,
                    Some(spec.subtitle.into()),
                    cx,
                ));
        match self.charts.get(spec.id) {
            Some(data) => {
                let caption = div()
                    .id(ElementId::from(format!("{}-caption", spec.id)))
                    .test_support()
                    .px_4()
                    .pb_3()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(muted)
                    .child(div().child(data.caption.clone()));
                // 补充说明一行一条（"2026-09、2026-10 没有工资表，柱位留空"）
                let caption = data.notes.iter().fold(caption, |caption, note| {
                    caption.child(div().child(note.clone()))
                });
                card = card
                    .child(self.render_chart_body(spec, data, cx))
                    .child(caption);
            }
            None => {
                card = card.child(
                    div()
                        .id(ElementId::from(format!("{}-empty", spec.id)))
                        .test_support()
                        .px_4()
                        .pb_4()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(muted)
                        .child(self.empty_text(spec.group)),
                );
            }
        }
        card.into_any_element()
    }

    /// 图表本体：外面套一层显式高度的容器（图表铺满父容器，自己不量高度）。
    fn render_chart_body(&self, spec: &ChartSpec, data: &ChartData, cx: &App) -> AnyElement {
        let plot_id = ElementId::from(format!("{}-plot", spec.id));
        // 读屏软件的图说明：图名加合计/人数（图表本身画的是像素，读屏读不到数据）
        let label = format!("{}，{}", spec.title, data.caption);
        let is_count = spec.group == Group::Headcount;
        let chart = match spec.kind {
            ChartKind::Bars => {
                self.bar_chart(data, plot_id, label, is_count, BarAlignment::Bottom, cx)
            }
            ChartKind::BarsHorizontal => {
                self.bar_chart(data, plot_id, label, is_count, BarAlignment::Left, cx)
            }
            ChartKind::Pie => self.pie_chart(data, plot_id, label, is_count, cx),
        };
        div()
            .id(spec.id)
            .test_support()
            .w_full()
            .h(CHART_HEIGHT)
            .flex_shrink_0()
            .child(chart)
            .into_any_element()
    }

    /// 柱状图 / 条形图。横向（`BarAlignment::Left`）给部门、学历这类长类目：
    /// 类目文字由组件库画在轴上，按最长的一条留出位置，不用界面自己截。
    ///
    /// 数值：人数直接画；金额在这里从"分"换成元（组件只收浮点数，红线 6 的唯一例外）。
    /// 柱顶 / 条尾都标数；金额 1 万元以上写成"29.7万"（[`compact_money`]），竖向图的纵轴在
    /// 最大刻度到 5 万元以上时也用"万"（原来是 300,000 这种长数）。
    /// 编辑中的月份柱子画成淡色、类目文字带星；没有工资表的月份留着柱位、不画柱。
    fn bar_chart(
        &self,
        data: &ChartData,
        plot_id: ElementId,
        label: String,
        is_count: bool,
        alignment: BarAlignment,
        cx: &App,
    ) -> AnyElement {
        let horizontal = alignment == BarAlignment::Left;
        let max_abs = data
            .points
            .iter()
            .map(|point| point.value.unsigned_abs())
            .max()
            .unwrap_or(0);
        // 纵轴刻度用不用"万"：只看金额图，按这张图最大的数定，整条轴一种写法
        let axis_in_wan = !is_count && max_abs >= WAN_AXIS_CENTS as u64;
        // 竖向图柱子多了（两年的逐月图）柱顶数字会挤在一起，就不标；横向图的数值在条尾，不怕
        let label_bars = horizontal || data.points.len() <= MAX_LABELLED_BARS;
        let muted = cx.theme().muted_foreground;
        // 组件默认的柱色；编辑中的月份用同一个色的半透明
        let base = cx.theme().chart_2;
        let faded = Hsla { a: 0.45, ..base };
        let mut chart = BarChart::new(data.points.clone())
            .id(plot_id)
            .alignment(alignment)
            .band(|point: &ChartPoint| point.shown.clone().unwrap_or_else(|| point.label.clone()))
            .value(move |point: &ChartPoint| {
                if is_count {
                    point.value as f64
                } else {
                    point.value as f64 / 100.0
                }
            })
            .fill(
                move |point: &ChartPoint, _, _, _| {
                    if point.open { faded } else { base }
                },
            )
            // 横向条形图每根条的尾巴上都标了数值，不再画数值轴：人数这类小数值的刻度会算成
            // 0、3、5、8 这种不好看的数（2026-12-26 真实窗口截图）；竖向的柱状图画数值轴
            .value_axis(!horizontal)
            .value_tick_count(TICK_COUNT)
            .value_tick_format(move |value: f64| {
                if is_count {
                    integer_tick(value)
                } else {
                    tick_text(value, axis_in_wan)
                }
            })
            .max_band_width(px(48.))
            .tooltip_title(|point: &ChartPoint| point.label.clone().into())
            .tooltip_value(move |point: &ChartPoint, _| tooltip_value(point, is_count).into())
            .accessibility_label(label)
            .appear(false);
        if label_bars {
            // 柱顶 / 条尾的数字：没有工资表、被筛掉的月份不标（那不是 0）
            chart = chart
                .label(move |point: &ChartPoint| {
                    if point.missing || point.skipped {
                        String::new()
                    } else if is_count {
                        point.value.to_string()
                    } else {
                        compact_money(point.value)
                    }
                })
                .label_color(move |_: &ChartPoint| muted);
        }
        chart.into_any_element()
    }

    /// 饼图：构成。数值固定 f32，金额换算成元发生在喂给图表的这一行（展示边界）。
    /// 扇区旁边写"类目 + 占比"（占比在页面里按整数算好，见 `ChartPoint::with_share`）。
    fn pie_chart(
        &self,
        data: &ChartData,
        plot_id: ElementId,
        label: String,
        is_count: bool,
        cx: &App,
    ) -> AnyElement {
        // 每个扇区一色：主题自带的 5 个图表色，再多的扇区按色相派生（不写死色值）
        let slices: Vec<(ChartPoint, Hsla)> = data
            .points
            .iter()
            .enumerate()
            .map(|(index, point)| (point.clone(), palette(cx, index)))
            .collect();
        PieChart::new(slices)
            .id(plot_id)
            .value(move |slice: &(ChartPoint, Hsla)| {
                if is_count {
                    slice.0.value as f32
                } else {
                    // 金额"分"换算成元的浮点换算，只在这一行（饼图数值固定 f32）
                    slice.0.value as f32 / 100.0
                }
            })
            .color(|slice: &(ChartPoint, Hsla)| slice.1)
            .label(|slice: &(ChartPoint, Hsla)| {
                slice
                    .0
                    .shown
                    .clone()
                    .unwrap_or_else(|| slice.0.label.clone())
                    .into()
            })
            .tooltip_name(|slice: &(ChartPoint, Hsla)| slice.0.label.clone().into())
            .tooltip_value(move |slice: &(ChartPoint, Hsla), _, share| {
                slice_tooltip(is_count, slice.0.value, share).into()
            })
            .accessibility_label(label)
            .appear(false)
            .into_any_element()
    }
}

/// 柱状图的悬停数值："23 人"、"12,345.67 元"；没有工资表的月份直接说没有工资表（不是 0）。
fn tooltip_value(point: &ChartPoint, is_count: bool) -> String {
    if point.missing {
        "这个月没有工资表".to_string()
    } else if point.skipped {
        "这个月还在编辑，按“只看已封账的月份”没有计入".to_string()
    } else if is_count {
        format!("{} 人", point.value)
    } else if point.open {
        format!("{} 元（编辑中）", format_cents(point.value))
    } else {
        format!("{} 元", format_cents(point.value))
    }
}

/// 纵轴刻度的文字。组件给的是"元"的浮点数：先换回整数"分"再写（浮点只出现在这一行）。
/// `wan` 为真时 1 万元以上写"29.7万"，否则千分位的元。
fn tick_text(value_yuan: f64, wan: bool) -> String {
    let cents = (value_yuan * 100.0).round() as i64;
    if wan {
        compact_money(cents)
    } else {
        plain_yuan(cents)
    }
}

/// 金额的千分位写法，四舍五入到元："12,346"。
fn plain_yuan(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let yuan = (cents.unsigned_abs() + 50) / 100;
    format!("{sign}{}", group_thousands(yuan))
}

/// 金额的紧凑写法：1 万元（含）以上写"29.7万"（正好是整万时不带小数，"3万"），
/// 不到 1 万元写千分位的元。全程整数"分"运算。
fn compact_money(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let abs = cents.unsigned_abs();
    if abs < WAN_CENTS as u64 {
        return plain_yuan(cents);
    }
    // 以 0.1 万元为单位四舍五入：分 → 0.1 万元要除以 100,000
    let tenths = (u128::from(abs) * 10 + 500_000) / 1_000_000;
    let whole = tenths / 10;
    match tenths % 10 {
        0 => format!("{sign}{}万", group_thousands(whole as u64)),
        frac => format!("{sign}{whole}.{frac}万"),
    }
}

/// 人数刻度的文字：千分位整数（组件给的是浮点的数）。
fn integer_tick(value: f64) -> String {
    let rounded = value.round();
    let sign = if rounded < 0. { "-" } else { "" };
    format!("{sign}{}", group_thousands(rounded.abs() as u64))
}

/// 饼图扇区的提示文字："员工 23 人（76.7%）"。`share` 是组件算好的**百分数**（76.7 就是
/// 76.7%），这里只做显示，不再乘 100（2026-12-27 真实窗口里悬停显示过 7666.7%）。
/// 浮点只出现在这一个展示边界：数值本身早已按整数"分"算好。
fn slice_tooltip(is_count: bool, cents_or_count: i64, share: f32) -> String {
    if is_count {
        format!("{} 人（{share:.1}%）", cents_or_count)
    } else {
        format!("{} 元（{share:.1}%）", format_cents(cents_or_count))
    }
}

/// 图表配色：主题自带 5 个图表色；同屏超过 5 个扇区时，把前面的色按色相往后转出更多色
/// （从主题色派生，不写死十六进制色值）。
fn palette(cx: &App, index: usize) -> Hsla {
    let theme = cx.theme();
    let base = [
        theme.chart_1,
        theme.chart_2,
        theme.chart_3,
        theme.chart_4,
        theme.chart_5,
    ];
    let color = base[index % base.len()];
    let round = (index / base.len()) as f32;
    if round <= 0.0 {
        color
    } else {
        Hsla {
            h: (color.h + 0.13 * round) % 1.0,
            ..color
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ChartPoint, compact_money, plain_yuan, slice_tooltip, tick_text, tooltip_value};

    /// 占比已经是百分数：23 人占 30 人，组件给 76.666…，显示 76.7%。
    #[test]
    fn slice_tooltip_shows_the_share_as_given() {
        assert_eq!(slice_tooltip(true, 23, 76.666_66), "23 人（76.7%）");
        assert_eq!(
            slice_tooltip(false, 1_234_567, 12.5),
            "12,345.67 元（12.5%）"
        );
    }

    /// 1 万元以上写"万"（一位小数，整万不带小数）；不到 1 万写千分位的元。
    #[test]
    fn money_is_compact_above_ten_thousand() {
        // 297,000.00 元
        assert_eq!(compact_money(29_700_000), "29.7万");
        // 98,560.00 元 → 9.9 万；29,700.00 元 → 3 万（整万）
        assert_eq!(compact_money(9_856_000), "9.9万");
        assert_eq!(compact_money(2_970_000), "3万");
        // 1,234,567.00 元 → 123.5 万
        assert_eq!(compact_money(123_456_700), "123.5万");
        // 不到 1 万：千分位的元，四舍五入到元
        assert_eq!(compact_money(985_640), "9,856");
        assert_eq!(compact_money(999_999), "10,000");
        assert_eq!(plain_yuan(-123_456), "-1,235");
    }

    /// 纵轴刻度：组件给"元"的浮点数；用"万"时 1 万元以上写"10万""22.5万"，否则千分位。
    #[test]
    fn axis_ticks_follow_the_unit_of_the_chart() {
        assert_eq!(tick_text(300_000.0, true), "30万");
        assert_eq!(tick_text(225_000.0, true), "22.5万");
        assert_eq!(tick_text(5_000.0, true), "5,000", "不到 1 万的刻度照旧写元");
        assert_eq!(tick_text(225_000.0, false), "225,000");
        assert_eq!(tick_text(0.0, true), "0");
    }

    /// 没有工资表的月份，悬停直接说没有工资表；编辑中的月份带着"编辑中"。
    #[test]
    fn tooltips_name_the_months_without_payroll() {
        let mut missing = ChartPoint::new("2026-09", 0);
        missing.missing = true;
        assert_eq!(tooltip_value(&missing, false), "这个月没有工资表");
        let mut skipped = ChartPoint::new("2026-12", 0);
        skipped.skipped = true;
        assert_eq!(
            tooltip_value(&skipped, false),
            "这个月还在编辑，按“只看已封账的月份”没有计入"
        );
        let mut open = ChartPoint::new("2026-12", 123_456);
        open.open = true;
        assert_eq!(tooltip_value(&open, false), "1,234.56 元（编辑中）");
        assert_eq!(
            tooltip_value(&ChartPoint::new("2026-08", 23), true),
            "23 人"
        );
    }
}
