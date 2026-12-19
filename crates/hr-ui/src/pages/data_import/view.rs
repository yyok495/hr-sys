//! 数据导入页的画面：步骤条、每一步的内容、底部的"上一步 / 下一步"。
//!
//! 只是把页面里已有的状态摆出来；每一步能做什么、不能做什么由 [`DataImportPage`] 的方法决定。

use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::stepper::{Stepper, StepperItem};
use gpui_kit::component::{ActiveTheme, Disableable, StyledExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Div, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels,
    Render, SharedString, Styled, TestSupportExt, Window, div, px,
};

use super::{DataImportPage, NONE, STEPS, SheetChoice};
use crate::grid;
use crate::metrics::{quiet_danger_button, standard_button};
use crate::widgets;

/// 第三步的说明：系统会怎样处理表格里的内容，一条一行。
const NORMALIZING: [&str; 7] = [
    "合并单元格向下补齐：部门、所在单位只写在第一行的，每一行都填上。",
    "日期按多种写法识别：2019-07-15、2019/7/15、2019年7月15日、Excel 的日期格式都认；认不出的在下一步报错。",
    "合同的起止时间拆成开始日期、结束日期和期限类型（固定期限、无固定期限）。",
    "「年内考核情况」按「年份 + 结果」拆成逐年的考核记录。",
    "一格装了几条信息的拆开：紧急联系人和电话、职级和通道、毕业院校和专业、职称和职业资格。",
    "经济补偿金的情况里夹着的金额单独取出来，按元记录。",
    "年龄、工龄、序号这类算出来的列不导入：系统按截止日自己算，保持前后一致。",
];

/// 第一步、第二步里"表头"一栏的宽度。
const HEADER_WIDTH: Pixels = px(300.);
/// 第二步"对应名册的哪一列"下拉的宽度。
const MAPPING_WIDTH: Pixels = px(400.);
/// 第一步"对应哪张名册"下拉的宽度。
const KIND_WIDTH: Pixels = px(240.);
/// 第一步"行数"一栏的宽度。
const ROWS_WIDTH: Pixels = px(72.);
/// 第四步"身份证号已经在库里的人怎么办"下拉的宽度。
const EXISTING_WIDTH: Pixels = px(420.);
/// 校验结果表右边"选中的那一行"说明栏的宽度。
const DETAIL_WIDTH: Pixels = px(340.);

impl Render for DataImportPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .v_flex()
            .size_full()
            .gap_4()
            .child(widgets::page_header(
                "数据导入",
                "把现有的花名册导进系统：选文件、对好每一列、看清校验结果，确认之后才写入。写入之前程序自动备份。",
                cx,
            ))
            .child(self.render_steps(cx))
            .child(if self.step < 3 {
                // 前三步的内容可能很长，整体滚动（带滚动条）；内容包一层禁止收缩的
                // 容器：滚动容器里的子元素默认会被压缩塞进一屏。登记测试用的编号
                // 放在外面这层定高容器上（组件库的包装器不登记）。
                div()
                    .id("import-body")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .v_flex()
                            .gap_4()
                            .child(div().flex_shrink_0().child(self.render_step(cx)))
                            .overflow_y_scrollbar(),
                    )
                    .into_any_element()
            } else {
                // 校验和确认两步的表格自己管滚动、要占满可用高度；
                // 卡片靠 flex_1 撑满，所以这层必须是纵向 flex
                div()
                    .id("import-body")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .v_flex()
                    .child(self.render_step(cx))
                    .into_any_element()
            })
            .child(self.render_footer(cx))
    }
}

impl DataImportPage {
    /// 步骤条：走过的地方可以点回去。
    fn render_steps(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let page = cx.entity().downgrade();
        Stepper::new("import-steps")
            .selected_index(self.step)
            .items(STEPS.iter().map(|title| StepperItem::new().child(*title)))
            .on_click(move |step, _, cx| {
                let _ = page.update(cx, |page, cx| page.jump_to(*step, cx));
            })
    }

    /// 这一步的内容。
    fn render_step(&self, cx: &mut Context<Self>) -> AnyElement {
        match self.step {
            0 => self.render_pick(cx),
            1 => self.render_mapping(cx),
            2 => Self::render_normalizing(cx),
            3 => self.render_preview(cx),
            _ => self.render_confirm(cx),
        }
    }

    /// 这一步的问题说明：红字留在内容的最上面，不用弹窗。
    fn render_problem(&self) -> Option<AnyElement> {
        self.problem().map(|problem| {
            div()
                .id("import-problem")
                .test_support()
                .flex_shrink_0()
                .child(Alert::error("import-problem-inner", problem.to_string()))
                .into_any_element()
        })
    }

    /// 内容上面带上问题说明（有的话）。
    fn with_problem(&self, content: AnyElement) -> AnyElement {
        div()
            .v_flex()
            .gap_3()
            .children(self.render_problem())
            .child(content)
            .into_any_element()
    }

    /// 底部的一行：左边提示，右边"上一步 / 下一步"。
    fn render_footer(&self, cx: &mut Context<Self>) -> Div {
        let last = self.step + 1 == STEPS.len();
        let hint = match self.step {
            0 => "先确认每个工作表对应哪张名册，再点「下一步」。",
            1 => "认不出的列请在下拉里选；不需要的列保持「（不导入）」。",
            2 => "看清系统会怎样处理表格里的内容，再点「下一步」去校验。",
            3 => "有错误的行不能导入，全部通过后才能进入下一步。",
            _ => "确认之后才开始写入。",
        };
        div()
            .h_flex()
            .items_center()
            .justify_between()
            .gap_3()
            .flex_shrink_0()
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(hint),
            )
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .child(
                        standard_button("import-back")
                            .label("上一步")
                            .disabled(self.step == 0 || self.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
                    )
                    .when(!last, |this| {
                        this.child(
                            standard_button("import-next")
                                .primary()
                                .label("下一步")
                                .disabled(!self.can_next())
                                .on_click(cx.listener(|this, _, window, cx| this.next(window, cx))),
                        )
                    }),
            )
    }

    // --- 第一步：选文件 ---------------------------------------------------------

    fn render_pick(&self, cx: &mut Context<Self>) -> AnyElement {
        let actions: AnyElement = if self.busy {
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("正在读取文件…")
                .into_any_element()
        } else {
            div()
                .h_flex()
                .gap_2()
                .child(
                    standard_button("import-pick-file")
                        .primary()
                        .label("选择文件…")
                        .on_click(cx.listener(|this, _, window, cx| this.pick_file(window, cx))),
                )
                .when(self.path.is_some(), |this| {
                    this.child(
                        standard_button("import-pick-other")
                            .label("换一个文件")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.pick_file(window, cx)),
                            ),
                    )
                })
                .into_any_element()
        };
        let has_file = self.path.is_some();
        let path = self
            .path
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_default();
        let file_name = self.file_name.clone();
        let mut card = widgets::card(cx).child(widgets::card_header_actions(
            "选择文件",
            Some("支持 .xls 和 .xlsx。文件只在本机读取，内容不会外传，也不记进日志。".into()),
            actions,
            cx,
        ));
        if has_file {
            card = card
                .child(
                    div()
                        .px_4()
                        .pb_2()
                        .v_flex()
                        .gap_1()
                        .child(div().text_sm().font_semibold().child(file_name))
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(path),
                        ),
                )
                .child(self.render_sheet_list(cx));
        } else {
            card = card.child(widgets::nothing_here(
                "还没有选择文件。点右上角的「选择文件…」，选要导入的花名册。",
                cx,
            ));
        }
        self.with_problem(card.into_any_element())
    }

    /// 第一步的工作表清单：每个工作表一行，由使用者确认它对应哪张名册。
    fn render_sheet_list(&self, cx: &App) -> Div {
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        div()
            .px_4()
            .pb_4()
            .v_flex()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_3()
                    .py_2()
                    .text_xs()
                    .text_color(muted)
                    .child(div().w(HEADER_WIDTH).child("工作表"))
                    .child(div().flex_1().min_w_0().child("标题"))
                    .child(div().w(ROWS_WIDTH).text_right().child("行数"))
                    .child(div().w(KIND_WIDTH).child("对应哪张名册")),
            )
            .children(
                self.sheets
                    .iter()
                    .enumerate()
                    .map(|(ix, sheet)| Self::render_sheet_row(ix, sheet, muted, border)),
            )
    }

    fn render_sheet_row(
        ix: usize,
        sheet: &SheetChoice,
        muted: Hsla,
        border: Hsla,
    ) -> impl IntoElement {
        let title = sheet.scanned.title.trim();
        div()
            .id(format!("import-sheet-{ix}"))
            .test_support()
            .h_flex()
            .items_center()
            .gap_3()
            .py_2()
            .border_t_1()
            .border_color(border)
            .child(
                div()
                    .w(HEADER_WIDTH)
                    .min_w_0()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_sm()
                    .child(sheet.scanned.name.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_sm()
                    .text_color(muted)
                    .child(if title.is_empty() {
                        "（没有标题）".to_string()
                    } else {
                        title.to_string()
                    }),
            )
            .child(
                div()
                    .w(ROWS_WIDTH)
                    .text_sm()
                    .text_right()
                    .text_color(muted)
                    .child(format!("{} 行", sheet.scanned.row_count)),
            )
            .child(
                div()
                    .w(KIND_WIDTH)
                    .child(sheet.kind.control(format!("import-kind-{ix}"))),
            )
    }

    // --- 第二步：字段对应 -------------------------------------------------------

    fn render_mapping(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let mut body = div().v_flex().gap_4();
        for ix in 0..self.sheets.len() {
            if self.sheets[ix].plan.is_some() {
                body = body.child(self.render_mapping_card(ix, muted, border, cx));
            }
        }
        let any = self.sheets.iter().any(|sheet| sheet.plan.is_some());
        body = body.child(
            div()
                .h_flex()
                .items_center()
                .gap_3()
                .child(div().flex_1().min_w_0().text_sm().text_color(muted).child(
                    "调整过的对应可以记住：下次导入同一种名册时先按这次的对应来，不用再对一遍。",
                ))
                .child(
                    standard_button("import-save-template")
                        .label("记住这次的对应")
                        .disabled(!any)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.save_template(window, cx)),
                        ),
                ),
        );
        self.with_problem(body.into_any_element())
    }

    /// 一张要导入的工作表：文件里的每一列对应名册的哪一列。
    fn render_mapping_card(&self, ix: usize, muted: Hsla, border: Hsla, cx: &App) -> Div {
        let Some(plan) = self.sheets[ix].plan.as_ref() else {
            return div();
        };
        let mapped = self.sheets[ix]
            .mappings
            .iter()
            .filter(|choice| choice.code(cx).is_some_and(|code| code != NONE))
            .count();
        let subtitle: SharedString = format!(
            "对应「{}」· 共 {} 列，已对应 {mapped} 列。不需要的列保持「（不导入）」。",
            plan.kind.name(),
            plan.header.len()
        )
        .into();
        widgets::card(cx)
            .child(widgets::card_header(
                format!("工作表「{}」", plan.sheet),
                Some(subtitle),
                cx,
            ))
            .child(
                div()
                    .px_4()
                    .pb_3()
                    .v_flex()
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap_3()
                            .py_2()
                            .text_xs()
                            .text_color(muted)
                            .child(div().w(HEADER_WIDTH).child("文件里的表头"))
                            .child(div().w(px(20.)))
                            .child(div().w(MAPPING_WIDTH).child("对应名册的哪一列")),
                    )
                    .children(plan.header.iter().enumerate().map(|(col_ix, header)| {
                        self.render_mapping_row(ix, col_ix, header, muted, border, cx)
                    })),
            )
    }

    /// 一个文件列：表头文字、"对应名册的哪一列"的下拉；没有自动认出的用橙色提醒。
    fn render_mapping_row(
        &self,
        sheet_ix: usize,
        col_ix: usize,
        header: &str,
        muted: Hsla,
        border: Hsla,
        cx: &App,
    ) -> Div {
        let blank = header.trim().is_empty();
        let kept = self.sheets[sheet_ix].mappings[col_ix]
            .code(cx)
            .is_some_and(|code| code != NONE);
        let note = if blank {
            "空列，不导入"
        } else if kept {
            ""
        } else {
            "没有自动认出，请选择"
        };
        div()
            .h_flex()
            .items_center()
            .gap_3()
            .py_1()
            .border_t_1()
            .border_color(border)
            .child(
                div()
                    .w(HEADER_WIDTH)
                    .min_w_0()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_sm()
                    .child(if blank {
                        "（空列）".to_string()
                    } else {
                        header.to_string()
                    }),
            )
            .child(div().w(px(20.)).text_sm().text_color(muted).child("→"))
            .child(
                div().w(MAPPING_WIDTH).child(
                    self.sheets[sheet_ix].mappings[col_ix]
                        .control(format!("import-map-{sheet_ix}-{col_ix}")),
                ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(if kept { muted } else { cx.theme().warning })
                    .child(note),
            )
    }

    // --- 第三步：标准化说明 -----------------------------------------------------

    fn render_normalizing(cx: &App) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        widgets::card(cx)
            .child(widgets::card_header(
                "系统会怎样处理表格里的内容",
                Some("这一步自动完成，不用操作。处理不了的会在下一步逐行报出来。".into()),
                cx,
            ))
            .child(div().px_4().pb_4().v_flex().gap_2().children(
                NORMALIZING.iter().enumerate().map(|(ix, line)| {
                    div()
                        .h_flex()
                        .items_start()
                        .gap_2()
                        .text_sm()
                        .child(div().text_color(muted).child(format!("{}.", ix + 1)))
                        .child(div().min_w_0().child(*line))
                }),
            ))
            .into_any_element()
    }

    // --- 第四步：校验与预览 -----------------------------------------------------

    fn render_preview(&self, cx: &mut Context<Self>) -> AnyElement {
        let subtitle: SharedString = match self.preview_counts() {
            Some((insert, update, skip, errors)) => format!(
                "将新增 {insert} 人 · 更新 {update} 人 · 跳过 {skip} 行 · 有错误的 {errors} 行"
            )
            .into(),
            None => "还没有校验".into(),
        };
        let actions: AnyElement = div()
            .h_flex()
            .gap_2()
            .child(
                standard_button("import-reload")
                    .label("改完文件后重新读")
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _, window, cx| this.reload_file(window, cx))),
            )
            .child(
                standard_button("import-check")
                    .primary()
                    .label(if self.preview.is_some() {
                        "重新校验"
                    } else {
                        "开始校验"
                    })
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _, window, cx| this.check(window, cx))),
            )
            .into_any_element();
        let mut card = widgets::card(cx)
            .flex_1()
            .min_h_0()
            .child(widgets::card_header_actions(
                "校验与预览",
                Some(subtitle),
                actions,
                cx,
            ));
        card = card.child(self.render_check_options(cx));
        if let Some(preview) = &self.preview {
            card = card
                .child(self.render_new_items(&preview.new_items, cx))
                .child(self.render_table_caption(cx));
        }
        card = card.children(self.render_problem());
        // 表格在左、选中行的说明在右：说明放在表格下面会把表格挤得只剩两三行高
        card.child(
            div()
                .h_flex()
                .flex_1()
                .min_h_0()
                .gap_3()
                .px_4()
                .pb_3()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(grid::host(&self.table, &cx.entity())),
                )
                .child(self.render_row_detail(cx)),
        )
        .into_any_element()
    }

    /// 两个校验选项。
    fn render_check_options(&self, cx: &mut Context<Self>) -> Div {
        div()
            .px_4()
            .pb_3()
            .h_flex()
            .items_end()
            .gap_6()
            .flex_wrap()
            .child(
                Checkbox::new("import-add-missing")
                    .label("库里没有的单位、部门、职务、职级和取值自动新增")
                    .checked(self.add_missing)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.set_add_missing(*checked, cx)
                    })),
            )
            .child(widgets::field(
                "身份证号已经在库里的人",
                div()
                    .w(EXISTING_WIDTH)
                    .child(self.existing.control("import-on-existing")),
                cx,
            ))
    }

    /// 这次会自动新增的档案和取值，逐项列出，让使用者看清会多出什么。
    fn render_new_items(&self, items: &[String], cx: &App) -> Div {
        let muted = cx.theme().muted_foreground;
        let text = if items.is_empty() {
            "这次不会新增单位、部门、职务、职级和取值。".to_string()
        } else {
            format!(
                "库里没有、这次自动新增（{} 项）：{}",
                items.len(),
                items.join("、")
            )
        };
        div().px_4().pb_2().text_sm().text_color(muted).child(text)
    }

    /// 表格上面的一行：说明可以单击看详情，右边是"只看有问题的行"。
    fn render_table_caption(&self, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        div()
            .px_4()
            .pb_2()
            .h_flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child("单击一行，右边显示它的完整说明。"),
            )
            .child(
                Checkbox::new("import-only-problems")
                    .label("只看有错误或提醒的行")
                    .checked(self.only_problems)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.set_only_problems(*checked, cx)
                    })),
            )
    }

    /// 表格右边：选中的那一行的完整说明；没选时提示怎么点。
    fn render_row_detail(&self, cx: &App) -> impl IntoElement {
        let theme = cx.theme().clone();
        div()
            .id("import-row-detail")
            .test_support()
            .w(DETAIL_WIDTH)
            .h_full()
            .flex_shrink_0()
            .child(
                div()
                    .h_full()
                    .p_3()
                    .v_flex()
                    .gap_1()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .when_some(self.selected_detail(), |this, lines| {
                        this.children(lines.iter().enumerate().map(|(ix, line)| {
                            let color = match ix {
                                0 => theme.foreground,
                                _ if line.starts_with("错误") => theme.danger,
                                _ => theme.muted_foreground,
                            };
                            div()
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(color)
                                .child(line.clone())
                        }))
                    })
                    .when(self.selected_detail().is_none(), |this| {
                        this.child(
                            div().text_xs().text_color(theme.muted_foreground).child(
                                "单击左边的一行，这里显示它的每条错误、每条提醒和转换结果。",
                            ),
                        )
                    })
                    // 带滚动条的滚动容器（普通 overflow_y_scroll 不画滚动条）
                    .overflow_y_scrollbar(),
            )
    }

    // --- 第五步：确认写入 -------------------------------------------------------

    fn render_confirm(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.result.is_some() {
            return self.render_result(cx);
        }
        let lines = self.impact_lines();
        let mut card = widgets::card(cx).child(widgets::card_header(
            "确认导入",
            Some("核对下面的影响范围，确认之后才开始写入。".into()),
            cx,
        ));
        card = card.child(
            div()
                .px_4()
                .pb_4()
                .v_flex()
                .gap_2()
                .children(lines.iter().map(|line| div().text_sm().child(line.clone()))),
        );
        card = card.children(self.render_problem());
        let apply: AnyElement = if self.busy {
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("正在导入，请稍候…")
                .into_any_element()
        } else {
            div()
                .h_flex()
                .gap_2()
                .child(
                    quiet_danger_button("import-apply", cx)
                        .label("开始导入")
                        .on_click(cx.listener(|this, _, window, cx| this.ask_apply(window, cx))),
                )
                .into_any_element()
        };
        card.child(div().px_4().pb_4().h_flex().justify_end().child(apply))
            .into_any_element()
    }

    /// 导入完成之后的结果。
    fn render_result(&self, cx: &mut Context<Self>) -> AnyElement {
        let (inserted, updated, skipped) = self.result_counts().unwrap_or((0, 0, 0));
        let backup = self.result_backup().unwrap_or_default();
        let lines = [
            format!("新增 {inserted} 人、更新 {updated} 人、跳过 {skipped} 行。"),
            format!("导入前的备份：{backup}"),
            "员工档案、劳动合同、考核记录都已经导入，各页面显示的已是新的数据。".to_string(),
        ];
        let mut card = widgets::card(cx).child(widgets::card_header(
            "导入完成",
            Some("如果想回到导入前的样子，到「备份与恢复」用上面那份备份恢复。".into()),
            cx,
        ));
        card = card.child(
            div()
                .px_4()
                .pb_3()
                .v_flex()
                .gap_2()
                .children(lines.iter().map(|line| div().text_sm().child(line.clone()))),
        );
        card = card.children(self.render_problem());
        card.child(
            div()
                .px_4()
                .pb_4()
                .h_flex()
                .justify_end()
                .gap_2()
                .child(
                    standard_button("import-audit")
                        .label("查看操作日志")
                        .on_click(cx.listener(|this, _, window, cx| this.go_audit_log(window, cx))),
                )
                .child(
                    standard_button("import-restart")
                        .primary()
                        .label("再导入一个文件")
                        .on_click(cx.listener(|this, _, _, cx| this.restart(cx))),
                ),
        )
        .into_any_element()
    }
}
