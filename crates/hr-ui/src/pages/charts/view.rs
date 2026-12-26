//! "分析图表"页的绘制：筛选卡片、三组图表卡片、每张图的配置。
//!
//! 图表元素自己不量内容高度（铺满父容器），所以每张图都放进一个显式高度的容器里；
//! 无头测试找不到图表本身（它没登记进测试登记表），找的是这些带编号的外层容器。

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

use super::{CHARTS, ChartData, ChartKind, ChartSpec, ChartsPage, Group};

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

    /// 一张图的卡片：标题行、图表容器、说明行；没数据时容器换成一句灰色说明，不留 260px 的空白。
    fn render_chart_card(&self, spec: &ChartSpec, cx: &App) -> AnyElement {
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
                card = card.child(self.render_chart_body(spec, data, cx)).child(
                    div()
                        .id(ElementId::from(format!("{}-caption", spec.id)))
                        .test_support()
                        .px_4()
                        .pb_3()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(data.caption.clone()),
                );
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
                        .text_color(cx.theme().muted_foreground)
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
            ChartKind::Bars => self.bar_chart(data, plot_id, label, is_count, BarAlignment::Bottom),
            ChartKind::BarsHorizontal => {
                self.bar_chart(data, plot_id, label, is_count, BarAlignment::Left)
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
    fn bar_chart(
        &self,
        data: &ChartData,
        plot_id: ElementId,
        label: String,
        is_count: bool,
        alignment: BarAlignment,
    ) -> AnyElement {
        let mut chart = BarChart::new(data.points.clone())
            .id(plot_id)
            .alignment(alignment)
            .band(|point: &(String, i64)| point.0.clone())
            // 红线 6 的唯一例外：算好的金额只在喂给图表的这一行换成元（组件只收浮点数）；人数直接画
            .value(move |point: &(String, i64)| {
                if is_count {
                    point.1 as f64
                } else {
                    point.1 as f64 / 100.0
                }
            })
            // 横向条形图每根条的尾巴上都标了数值（见下面的 label），不再画数值轴：人数这类小数值
            // 的刻度会算成 0、3、5、8 这种不好看的数（2026-12-26 真实窗口截图）；竖向的月份柱状图
            // 没有条尾数值，数值轴照画
            .value_axis(alignment != BarAlignment::Left)
            .value_tick_count(TICK_COUNT)
            .value_tick_format(integer_tick)
            .max_band_width(px(48.))
            .tooltip_title(|point: &(String, i64)| point.0.clone().into())
            .tooltip_value(move |point: &(String, i64), _| {
                if is_count {
                    format!("{} 人", point.1)
                } else {
                    format!("{} 元", format_cents(point.1))
                }
                .into()
            })
            .accessibility_label(label)
            .appear(false);
        // 横向条形图在条尾补数值文字（竖向的月份柱不补，免得挤）
        if alignment == BarAlignment::Left {
            chart = chart.label(|point: &(String, i64)| integer_tick(point.1 as f64));
        }
        chart.into_any_element()
    }

    /// 饼图：构成。数值固定 f32，金额换算成元发生在喂给图表的这一行（展示边界）。
    fn pie_chart(
        &self,
        data: &ChartData,
        plot_id: ElementId,
        label: String,
        is_count: bool,
        cx: &App,
    ) -> AnyElement {
        // 每个扇区一色：主题自带的 5 个图表色，再多的扇区按色相派生（不写死色值）
        let slices: Vec<(String, i64, Hsla)> = data
            .points
            .iter()
            .enumerate()
            .map(|(index, (name, value))| (name.clone(), *value, palette(cx, index)))
            .collect();
        PieChart::new(slices)
            .id(plot_id)
            .value(move |slice: &(String, i64, Hsla)| {
                if is_count {
                    slice.1 as f32
                } else {
                    // 金额"分"换算成元的浮点换算，只在这一行（饼图数值固定 f32）
                    slice.1 as f32 / 100.0
                }
            })
            .color(|slice: &(String, i64, Hsla)| slice.2)
            .label(|slice: &(String, i64, Hsla)| slice.0.clone().into())
            .tooltip_name(|slice: &(String, i64, Hsla)| slice.0.clone().into())
            .tooltip_value(move |slice: &(String, i64, Hsla), _, share| {
                slice_tooltip(is_count, slice.1, share).into()
            })
            .accessibility_label(label)
            .appear(false)
            .into_any_element()
    }
}

/// 数值轴刻度和条尾数值的文字：千分位整数（金额单位元、人数直接数）。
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
    use super::slice_tooltip;

    /// 占比已经是百分数：23 人占 30 人，组件给 76.666…，显示 76.7%。
    #[test]
    fn slice_tooltip_shows_the_share_as_given() {
        assert_eq!(slice_tooltip(true, 23, 76.666_66), "23 人（76.7%）");
        assert_eq!(
            slice_tooltip(false, 1_234_567, 12.5),
            "12,345.67 元（12.5%）"
        );
    }
}
