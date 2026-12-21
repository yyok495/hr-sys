//! 数据导入页的画面：步骤条、每一步的内容、底部的"上一步 / 下一步"。
//!
//! 只是把页面里已有的状态摆出来；每一步能做什么、不能做什么由 [`DataImportPage`] 的方法决定。

use gpui_kit::assets::IconName;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::stepper::{Stepper, StepperItem};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, StyledExt};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Div, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels,
    Render, SharedString, Styled, TestSupportExt, Window, div, px,
};

use super::{DataImportPage, NONE, STEPS, SheetChoice};
use crate::grid;
use crate::metrics::{inline_button, quiet_danger_button, standard_button};
use crate::widgets;
use hr_app::ImportPreview;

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
/// 第一步对文件的说明：卡片标题后面和选文件区里各写一遍。
const FILE_NOTE: &str = "支持 .xls 和 .xlsx。文件只在本机读取，内容不会外传，也不记进日志。";
/// 第四步"身份证号已经在库里的人怎么办"下拉的宽度。说明写在下拉左边、和别的选项同一行，
/// 所以不取满：最长的一个选项"更新已有档案（表里空着的项保留原值）"放得下就行。
const EXISTING_WIDTH: Pixels = px(320.);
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
        let has_file = self.path.is_some();
        // 提示跟着这一步的进度走：还没选文件时先告诉人从哪儿开始
        let has_errors = self
            .preview
            .as_ref()
            .is_some_and(|preview| preview.error_rows > 0);
        let hint = match self.step {
            0 if has_file => "确认每个工作表对应哪张名册，再点「下一步」。",
            0 => "先点「选择文件…」，选要导入的花名册（.xls 或 .xlsx）。",
            1 => "认不出的列请在下拉里选；不需要的列保持「（不导入）」。",
            2 => "看清系统会怎样处理表格里的内容，再点「下一步」去校验。",
            // 有错误时"怎么办"写在这一行：表格上面不再另画一条红色的提示条，把高度留给表格
            3 if has_errors => {
                "有错误的行不能导入：改正文件后点「改完文件后重新读」，或者回到前面的步骤调整对应关系。"
            }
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

    /// "打印空白入职表…"按钮（两个分支各建一份实例）。
    fn onboarding_button(cx: &Context<Self>) -> gpui_kit::component::button::Button {
        standard_button("import-onboarding-form")
            .label("打印空白入职表…")
            .on_click(cx.listener(|this, _, window, cx| this.save_onboarding_form(window, cx)))
    }

    /// 第一步：选文件。还没选时，整块是一个居中的选文件区（图标、说明、"选择文件…"和
    /// "打印空白入职表…"按钮）；选了之后，右上角留一个"换一个文件"，下面列文件和工作表。
    fn render_pick(&self, cx: &mut Context<Self>) -> AnyElement {
        let has_file = self.path.is_some();
        // 空白入职表的入口在两个分支里各建一份（按钮不是 Copy，不能两处共用一个实例）
        let mut card = widgets::card(cx);
        if self.busy {
            card = card.child(widgets::card_header_actions(
                "选择文件",
                Some(FILE_NOTE.into()),
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("正在读取文件…"),
                cx,
            ));
        } else if has_file {
            card = card.child(widgets::card_header_actions(
                "选择文件",
                Some(FILE_NOTE.into()),
                div()
                    .h_flex()
                    .gap_2()
                    .child(Self::onboarding_button(cx))
                    .child(
                        standard_button("import-pick-other")
                            .label("换一个文件")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.pick_file(window, cx)),
                            ),
                    ),
                cx,
            ));
        } else {
            card = card.child(widgets::card_header("选择文件", None, cx));
        }
        if has_file {
            let path = self
                .path
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_default();
            card = card
                .child(
                    div()
                        .px_4()
                        .pb_2()
                        .v_flex()
                        .gap_1()
                        .child(
                            div()
                                .text_sm()
                                .font_semibold()
                                .child(self.file_name.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(path),
                        ),
                )
                .child(self.render_sheet_list(cx));
        } else {
            // 选文件的按钮放在说明的正下方：以前按钮在卡片右上角、说明在中间，两头找
            card = card.child(
                div().flex_1().flex_shrink_0().child(widgets::empty_state(
                    IconName::FileSpreadsheet,
                    "选择要导入的花名册",
                    FILE_NOTE,
                    Some(
                        div()
                            .h_flex()
                            .gap_2()
                            .child(
                                standard_button("import-pick-file")
                                    .primary()
                                    .label("选择文件…")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.pick_file(window, cx)
                                    })),
                            )
                            .child(Self::onboarding_button(cx))
                            .into_any_element(),
                    ),
                )),
            );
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
        let theme = cx.theme().clone();
        // 标题后面是校验汇总，"有 N 行有错误"单独写成红色。以前在下面另外画一条红色的提示条，
        // 和这里说的是同一件事，却要占掉一行多的高度；怎么办则写在最下面一行提示里
        let counts = div()
            .h_flex()
            .items_center()
            .flex_wrap()
            .gap_x_2()
            .text_xs()
            .text_color(theme.muted_foreground)
            .when_some(
                self.preview_counts(),
                |this, (insert, update, skip, errors)| {
                    this.child(format!(
                        "将新增 {insert} 人 · 更新 {update} 人 · 跳过 {skip} 行"
                    ))
                    .child(if errors > 0 {
                        div()
                            .id("import-error-count")
                            .test_support()
                            .font_semibold()
                            .text_color(theme.danger)
                            .child(format!("有 {errors} 行有错误，不能导入"))
                            .into_any_element()
                    } else {
                        div().child("没有错误").into_any_element()
                    })
                },
            )
            .when(self.preview.is_none(), |this| this.child("还没有校验"));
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
        // 表格上面的内容越少，校验结果表能看到越多行（使用者 2026-12-19 指出原来占得太高）：
        // 标题一行、选项一行、自动新增的数量一行，其余都收起来
        let mut card =
            widgets::card(cx)
                .flex_1()
                .min_h_0()
                .child(widgets::card_header_actions_with(
                    "校验与预览",
                    counts,
                    actions,
                ));
        card = card.child(self.render_check_options(cx));
        if let Some(preview) = &self.preview {
            card = card.child(self.render_new_items(preview, cx));
            // 有错误的行、又没勾"自动新增"：空库里最常见的就是这个原因，用一行告诉人怎么办
            if let Some(hint) = self.add_missing_hint() {
                card = card.child(Self::hint_line("import-add-missing-hint", hint, &theme));
            }
        } else {
            // 校验没做成时说明原因。有错误的行已经在标题里用红字写了，不再重复画提示条
            card = card.children(self.render_problem());
        }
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

    /// 一行带灯泡图标的提醒（橙色：只是提醒，不是错误）。表格上面的每一行都在挤占校验结果表的高度，
    /// 所以提醒也只占一行。
    fn hint_line(
        id: &'static str,
        text: &str,
        theme: &gpui_kit::component::Theme,
    ) -> impl IntoElement {
        div()
            .id(id)
            .test_support()
            .flex_shrink_0()
            .px_4()
            .pb_2()
            .h_flex()
            .items_center()
            .gap_2()
            .text_sm()
            .text_color(theme.warning)
            .child(Icon::new(IconName::Lightbulb).small())
            .child(text.to_string())
    }

    /// 两个校验选项和"只看有问题的行"并成一行。下拉的说明原来写在控件上面，这一块要占两行高，
    /// 现在写在下拉的左边；窗口窄到放不下时才换行。
    fn render_check_options(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("import-check-options")
            .test_support()
            .flex_shrink_0()
            .px_4()
            .pb_2()
            .h_flex()
            .items_center()
            .flex_wrap()
            .gap_x_6()
            .gap_y_2()
            .child(
                Checkbox::new("import-add-missing")
                    .label("库里没有的单位、部门、职务、职级和取值自动新增")
                    .checked(self.add_missing)
                    .on_click(cx.listener(|this, checked: &bool, window, cx| {
                        this.set_add_missing(*checked, window, cx)
                    })),
            )
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_sm().child("身份证号已经在库里的人"))
                    .child(
                        div()
                            .w(EXISTING_WIDTH)
                            .child(self.existing.control("import-on-existing")),
                    ),
            )
            .when(self.preview.is_some(), |this| {
                // 校验过了才有"只看有问题的行"可说
                this.child(
                    Checkbox::new("import-only-problems")
                        .label("只看有错误或提醒的行")
                        .checked(self.only_problems)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.set_only_problems(*checked, cx)
                        })),
                )
            })
    }

    /// 这次会自动新增的档案和取值：先只给一行按类别的数量，整份清单收着，点"查看清单"才展开。
    /// 逐项列出来要占半屏，下面的校验结果表就只剩两三行高（使用者 2026-12-19 指出）。
    fn render_new_items(&self, preview: &ImportPreview, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let summary = if preview.new_items.is_empty() {
            "这次不会新增单位、部门、职务、职级和取值。".to_string()
        } else {
            let counts: Vec<String> = preview
                .new_item_counts
                .iter()
                .map(|(kind, count)| format!("{kind} {count}"))
                .collect();
            format!(
                "库里没有、这次自动新增 {} 项：{}。",
                preview.new_items.len(),
                counts.join("、")
            )
        };
        let mut block = div().v_flex().flex_shrink_0().child(
            div()
                .id("import-new-items")
                .test_support()
                .px_4()
                .pb_2()
                .h_flex()
                .items_center()
                .gap_2()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(div().min_w_0().truncate().child(summary))
                .when(!preview.new_items.is_empty(), |this| {
                    this.child(
                        inline_button("import-new-items-toggle")
                            .label(if self.show_new_items {
                                "收起清单"
                            } else {
                                "查看清单"
                            })
                            .flex_shrink_0()
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_new_items(cx))),
                    )
                }),
        );
        if self.show_new_items && !preview.new_items.is_empty() {
            // 展开的清单限高、超出时滚动（带滚动条的滚动容器；编号登记在它外面的限高容器上）
            block = block.child(
                div()
                    .id("import-new-items-list")
                    .test_support()
                    .mx_4()
                    .mb_2()
                    .max_h(px(132.))
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .p_3()
                            .max_h(px(132.))
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(div().flex_shrink_0().child(preview.new_items.join("、")))
                            .overflow_y_scrollbar(),
                    ),
            );
        }
        block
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
