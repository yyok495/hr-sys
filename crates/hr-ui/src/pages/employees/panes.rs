//! 员工详情面板各页签的内容：基本信息，合同 / 教育 / 职称 / 考核的记录列表，履历，离职内退。
//!
//! 这里只把服务层给的详情摆出来，不判断业务；每条记录后面的按钮调用 `record_actions`
//! 里的操作，身份证号的"显示 / 隐藏"调用 `actions`。

use gpui_kit::component::description_list::{DescriptionItem, DescriptionList};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme, Icon, IconName, Sizable, StyledExt};
use gpui_kit::{
    AnyElement, App, Context, ElementId, InteractiveElement, IntoElement, ParentElement, Pixels,
    StatefulInteractiveElement, Styled, TestSupportExt, div, px,
};

use hr_app::{EmployeeDetail, RecordId};

use super::records::RecordKind;
use super::{DetailTab, EmployeesPage, cents_text, muted_note, or_none};
use crate::grid::{TagKind, status_tag};
use crate::metrics::{inline_button, inline_danger_button, standard_button};
use crate::support::Go;
use crate::widgets;

/// 一段"名称: 值"列表按分栏的宽度一行放几对：每对至少放得下标签和大约五个字的值；
/// 至少两对，最多四对。分栏拖宽了，一行就多排几对，不用滚动就看得全。
fn columns_for(width: Pixels, label: Pixels) -> usize {
    // 卡片左右各有 16px 内边距
    let content = (f32::from(width) - 32.).max(0.);
    let pair = f32::from(label) + 100.;
    ((content / pair) as usize).clamp(2, 4)
}

/// 一段"名称: 值"列表：标签在左、值在右，不画边框。窄的时候每行两项，宽了按宽度多排。
fn section_list(width: Pixels) -> DescriptionList {
    DescriptionList::horizontal()
        .columns(columns_for(width, px(84.)))
        .label_width(px(84.))
        .bordered(false)
}

/// 同上，但标签栏更宽（"进入上级体系时间"八个字，塞进 84px 的标签栏会被切掉末尾两个字，
/// 读起来就成了另一个意思）。窄的时候每一项独占一行，宽了按宽度多排。
fn wide_section_list(width: Pixels) -> DescriptionList {
    DescriptionList::horizontal()
        .columns(columns_for(width, px(112.)))
        .label_width(px(112.))
        .bordered(false)
}

/// 同上，但标签栏再宽一些（144px）：详情"内退"一栏的标签有十个字（"内退时生活费（税前）"），
/// 塞进 112px 的标签栏会折成两行（2026-12-26 真实窗口看到的）。窄的时候每一项独占一行，宽了按宽度多排。
fn early_section_list(width: Pixels) -> DescriptionList {
    DescriptionList::horizontal()
        .columns(columns_for(width, px(144.)))
        .label_width(px(144.))
        .bordered(false)
}

/// 详情"内退"一栏一行排几对、各项占几格：标签栏比别的列表宽，要按它自己的宽度另算
/// （分栏窄时每一项独占一行；宽了前四项各占一格，最后一项占满这一行剩下的）。
fn early_spans(width: Pixels) -> (usize, usize) {
    let columns = columns_for(width, px(144.));
    if columns >= 3 {
        (1, columns - 1)
    } else {
        (2, 2)
    }
}

/// 金额（"分"）显示成 `X 元`；没有时是"—"。详情"内退"一栏的两个新行（现行生活费、最近一期实发）
/// 用它：没有现行标准、还没有工资表时不是"未登记"，是本来就没有这一笔。
fn yuan_or_dash(cents: Option<i64>) -> String {
    cents.map_or_else(
        || "—".to_string(),
        |cents| format!("{} 元", hr_domain::money::format_cents(cents)),
    )
}

/// "退休"一栏的各项：名称和值。算不出法定退休日期时只有一句说明。
pub(super) fn retirement_lines(detail: &EmployeeDetail) -> Vec<(String, String)> {
    let retirement = &detail.retirement;
    let day_text = |day: hr_domain::civil::Date| hr_domain::dates::format_day(day);
    let Some(current) = &retirement.current else {
        return vec![(
            "退休".to_string(),
            "算不出法定退休日期：请先到「系统管理 › 系统参数」录入法定退休年龄表，并确认档案里填了出生日期和性别。"
                .to_string(),
        )];
    };
    // 女职工按 50 岁还是 55 岁退休各地认定口径不同：没设置类别时是估算，要提醒核对
    let category = if retirement.category_set || !retirement.estimated {
        current.label.clone()
    } else {
        format!("未设置（按{}估算，请核对）", current.label)
    };
    let planned = match retirement.planned_on {
        // 计划日期还在，但年龄表改过之后已经不在允许的范围里
        Some(planned) if retirement.plan_kind.is_empty() => {
            format!("{}（已不在允许的范围里，请修改）", day_text(planned))
        }
        Some(planned) => format!("{}（{}）", day_text(planned), retirement.plan_kind),
        None => "未设置，按法定退休日期".to_string(),
    };
    vec![
        ("退休年龄类别".to_string(), category),
        ("法定退休日期".to_string(), day_text(current.statutory_on)),
        (
            "改革前法定退休日期".to_string(),
            day_text(current.original_on),
        ),
        ("计划退休日期".to_string(), planned),
        (
            "确认日期".to_string(),
            retirement
                .confirmed_on
                .map_or_else(|| "无".to_string(), day_text),
        ),
        (
            "备注".to_string(),
            if retirement.note.is_empty() {
                "无".to_string()
            } else {
                retirement.note.clone()
            },
        ),
    ]
}

impl EmployeesPage {
    /// 详情面板当前页签的内容。最外层带页签编号，界面测试靠它确认页签确实切换了。
    /// `width` 是详情分栏现在的宽度，决定"名称: 值"一行排几对。
    pub(super) fn render_detail_pane(
        &self,
        detail: &EmployeeDetail,
        width: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane = match self.active_tab {
            DetailTab::Basic => self.render_basic(detail, width, cx),
            DetailTab::Contracts => {
                self.render_records(detail, RecordKind::Contract, "还没有登记劳动合同。", cx)
            }
            DetailTab::Education => {
                self.render_records(detail, RecordKind::Education, "还没有登记教育背景。", cx)
            }
            DetailTab::Qualifications => self.render_records(
                detail,
                RecordKind::Qualification,
                "没有登记职称或资格证书。",
                cx,
            ),
            DetailTab::Changes => self.render_changes(detail, cx),
            DetailTab::Assessments => {
                self.render_records(detail, RecordKind::Assessment, "还没有登记年度考核。", cx)
            }
            DetailTab::Leave => self.render_leave(detail, width, cx),
            // 工资社保的年度明细自己是一个实体（自己响应换年度、点月份），按分栏宽度交给它画
            DetailTab::Pay => self
                .pay_year
                .update(cx, |pane, cx| pane.render_pane(width, cx)),
        };

        div()
            .id(ElementId::from(format!(
                "employee-tab-{}",
                self.active_tab.key()
            )))
            .test_support()
            .child(pane)
            .into_any_element()
    }

    /// "基本信息"页签。
    fn render_basic(
        &self,
        detail: &EmployeeDetail,
        width: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = &detail.row;
        let theme = cx.theme().clone();
        // 申请查看过才显示完整号码，平时是掩码
        let revealed = self.revealed_id_number().is_some();
        let id_number = self
            .revealed_id_number()
            .map_or_else(|| detail.id_number_masked.clone(), str::to_string);
        // 分栏窄时政治面貌、身份证号占满一整行，免得折行；宽了政治面貌只占一格，身份证号（十八位）仍占两格
        let columns = columns_for(width, px(84.));
        let identity = section_list(width)
            .child(DescriptionItem::new("性别").value(row.gender.clone()))
            .child(DescriptionItem::new("民族").value(detail.ethnicity.clone()))
            .child(DescriptionItem::new("籍贯").value(detail.native_place.clone()))
            .child(DescriptionItem::new("出生日期").value(detail.birth_date.clone()))
            .child(
                DescriptionItem::new("政治面貌")
                    .value(detail.political_status.clone())
                    .span(if columns >= 3 { 1 } else { 2 }),
            )
            .child(DescriptionItem::new("身份证号").value(id_number).span(2));
        let id_note = if revealed {
            "完整号码只显示到换人或点「隐藏完整号码」为止。"
        } else {
            "平时只显示掩码；查看完整号码会记进操作日志。"
        };
        let id_toggle = if revealed {
            inline_button("employee-id-hide")
                .icon(Icon::new(IconName::EyeOff).small())
                .label("隐藏完整号码")
                .on_click(cx.listener(|this, _, _, cx| this.hide_id_number(cx)))
        } else {
            inline_button("employee-id-show")
                .icon(Icon::new(IconName::Eye).small())
                .label("显示完整号码")
                .on_click(cx.listener(|this, _, window, cx| this.reveal_id_number(window, cx)))
        };
        // 合同到期日只照实显示；"提前多少天提醒"在到期提醒页按系统参数算。
        // 名称都长，标签栏用宽的那一种，名称写全。分栏窄时每一项独占一行；宽了（三个字宽的日期放得下）
        // 一行排几项
        let short = if columns_for(width, px(112.)) >= 3 {
            1
        } else {
            2
        };
        let mut service_dates = wide_section_list(width)
            .child(
                DescriptionItem::new("参加工作时间")
                    .value(detail.work_start_on.clone())
                    .span(short),
            )
            .child(
                DescriptionItem::new("进入上级体系时间")
                    .value(detail.system_start_on.clone())
                    .span(short),
            );
        // 复职过的人："进入本公司时间"是最近一次入职的日期，最初那次单独列出来
        if let Some(first) = &detail.first_joined_company_on {
            service_dates = service_dates.child(
                DescriptionItem::new("初次进入本公司")
                    .value(first.clone())
                    .span(short),
            );
        }
        let service_dates = service_dates
            .child(
                DescriptionItem::new("进入本公司时间")
                    .value(row.joined_company_on.clone())
                    .span(short),
            )
            .child(
                DescriptionItem::new("劳动合同到期")
                    .value(row.contract.display())
                    .span(short),
            );
        // 地址、备注可能很长，占满一整行；紧急联系人一行放得下两格
        let full = columns_for(width, px(112.));
        let contact = wide_section_list(width)
            .child(
                DescriptionItem::new("联系地址")
                    .value(detail.address.clone())
                    .span(full),
            )
            .child(
                DescriptionItem::new("紧急联系人")
                    .value(format!(
                        "{} · {} · {}",
                        detail.emergency_contact_name,
                        detail.emergency_contact_relation,
                        detail.emergency_contact_phone
                    ))
                    .span(2),
            )
            .child(
                DescriptionItem::new("备注")
                    .value(or_none(&detail.note))
                    .span(full),
            );

        div()
            .v_flex()
            .gap_4()
            .child(
                div()
                    .v_flex()
                    .child(widgets::section_title("身份信息", cx))
                    .child(identity)
                    .child(
                        // 按钮不折行，右边的说明占剩下的宽度、放不下时折行（不写 flex_1 + min_w_0
                        // 的话说明不会折行，会伸出分栏被切掉）
                        div()
                            .mt_2()
                            .h_flex()
                            .items_start()
                            .gap_2()
                            .child(div().flex_shrink_0().child(id_toggle))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .line_height(px(20.))
                                    .text_color(theme.muted_foreground)
                                    .child(id_note),
                            ),
                    ),
            )
            .child(
                div()
                    .v_flex()
                    .child(widgets::section_title("时间", cx))
                    .child(service_dates),
            )
            .child(
                div()
                    .v_flex()
                    .child(widgets::section_title("联系", cx))
                    .child(contact),
            )
            .child(self.render_retirement(detail, width, cx))
            .into_any_element()
    }

    /// "退休"一栏：类别、法定退休日期和退休计划；能修改档案的人后面带"设置退休计划…"。
    fn render_retirement(
        &self,
        detail: &EmployeeDetail,
        width: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let lines = retirement_lines(detail);
        let has_plan = detail.retirement.planned_on.is_some() || detail.retirement.category_set;
        let mut section = div().v_flex().child(widgets::section_title("退休", cx));
        if lines.len() == 1 {
            // 算不出法定退休日期：只有一句说明
            section = section.child(muted_note(&lines[0].1, &theme));
        } else {
            let columns = columns_for(width, px(112.));
            // 分栏窄时每一项独占一行；宽了日期只占一格，类别和计划日期（带着"弹性提前"这类字样）占两格，备注占满一行
            let mut rows = wide_section_list(width);
            for (name, value) in &lines {
                let span = if columns < 3 {
                    2
                } else if matches!(
                    name.as_str(),
                    "法定退休日期" | "改革前法定退休日期" | "确认日期"
                ) {
                    1
                } else if name == "备注" {
                    columns
                } else {
                    2
                };
                rows = rows.child(
                    DescriptionItem::new(name.clone())
                        .value(value.clone())
                        .span(span),
                );
            }
            section = section.child(rows);
        }
        // 已作废的档案、已离职或退休的人不能再办退休计划：不显示按钮
        if !detail.row.voided && hr_domain::status_flow::adjustment_allowed(&detail.row.status_code)
        {
            section = section.child(
                div()
                    .mt_2()
                    .h_flex()
                    .items_start()
                    .gap_2()
                    .child(div().flex_shrink_0().child(
                        inline_button("employee-retire-plan")
                            .icon(Icon::new(IconName::Calendar).small())
                            .label(if has_plan {
                                "修改退休计划…"
                            } else {
                                "设置退休计划…"
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_retirement_plan(window, cx)
                            })),
                    ))
                    .child(
                        // 说明占剩下的宽度、放不下时折行（不写 flex_1 + min_w_0 会伸出分栏被切掉）
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .line_height(px(20.))
                            .text_color(theme.muted_foreground)
                            .child("计划退休日期按和本人商量的结果填，到期提醒按它算；不填按法定退休日期。"),
                    ),
            );
        }
        section.into_any_element()
    }

    /// 合同、教育、职称、考核四个页签：右上角一个"新增"按钮，下面一列记录，每条可以修改、作废。
    /// 已作废的档案只能看，这些按钮都不画。
    fn render_records(
        &self,
        detail: &EmployeeDetail,
        kind: RecordKind,
        empty_text: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let locked = detail.row.voided;
        let mut pane = div().v_flex().child(widgets::section_header(
            kind.label(),
            (!locked).then(|| add_button(kind.key(), kind, cx)),
            cx,
        ));
        let lines = record_lines(kind, detail, cx);
        if lines.is_empty() {
            pane = pane.child(muted_note(empty_text, cx.theme()));
        }
        pane.children(lines.into_iter().enumerate().map(|(ix, line)| {
            let RecordLine {
                id,
                title,
                text,
                tag,
            } = line;
            let prefix = format!("{}-{ix}", kind.key());
            let actions = (!locked).then(|| line_actions(&prefix, kind, id, &text, cx));
            widgets::record_line(
                title,
                tag.map(IntoElement::into_any_element),
                text,
                actions,
                cx,
            )
        }))
        .into_any_element()
    }

    /// "履历"页签：办理状态变动时由系统写入，新的在前。
    ///
    /// 最新的一条可以撤销（按钮点开确认框，写明撤销后变回什么样、要填原因）；已撤销的留着不删，
    /// 变灰并标"已撤销"。要办新的变动点右上角的"去办理"。已作废的档案只能看。
    fn render_changes(&self, detail: &EmployeeDetail, cx: &mut Context<Self>) -> AnyElement {
        let locked = detail.row.voided;
        let go = (!locked).then(|| {
            div()
                .h_flex()
                .items_center()
                .child(
                    standard_button("record-go-status")
                        .label("去办理")
                        .on_click(
                            cx.listener(|this, _, window, cx| this.go_status_change(window, cx)),
                        ),
                )
                .into_any_element()
        });
        let mut pane = div()
            .v_flex()
            .child(widgets::section_header("变动履历", go, cx));
        if detail.changes.is_empty() {
            pane = pane.child(muted_note(
                "还没有变动记录。入职、调岗、离职、内退等在「状态变动」办理之后，这里按时间列出每次变动。",
                cx.theme(),
            ));
        }
        let muted = cx.theme().muted_foreground;
        for (ix, record) in detail.changes.iter().enumerate() {
            // 撤销过的：标签写明，说明里带上撤销的原因，整行变灰
            let tag = record
                .voided
                .then(|| status_tag(TagKind::Neutral, "已撤销", cx).into_any_element());
            let text = if record.voided {
                format!(
                    "{} · 经办人：{} · 撤销原因：{}",
                    record.description, record.operator, record.void_reason
                )
            } else if record.reason.is_empty() {
                format!("{} · 经办人：{}", record.description, record.operator)
            } else {
                format!(
                    "{} · 经办人：{} · 原因：{}",
                    record.description, record.operator, record.reason
                )
            };
            let undo = (record.can_undo && !locked).then(|| change_undo_button(ix, cx));
            let line = widgets::record_line(
                format!("{} · {}", record.date, record.title),
                tag,
                text,
                undo,
                cx,
            );
            pane = pane.child(if record.voided {
                line.text_color(muted)
            } else {
                line
            });
        }
        pane.into_any_element()
    }

    /// "离职内退"页签：现行一段的离职和内退信息可以补录、更正；正常办理请到「状态变动」。
    /// 复职过的人，复职之前各段的离职记录是历史，只读。已作废的档案只能看。
    fn render_leave(
        &self,
        detail: &EmployeeDetail,
        width: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let locked = detail.row.voided;
        // 分栏窄时每一项独占一行；宽了日期、金额占一格，原因、说明这类长文字占满这一行剩下的
        let columns = columns_for(width, px(112.));
        let (short, rest) = if columns >= 3 {
            (1, columns - 1)
        } else {
            (2, 2)
        };
        let mut pane = div().v_flex();
        if detail.departure.is_none() && detail.early_retirement.is_none() {
            pane = pane.child(muted_note(
                "没有办理过离职或内退。要办理请到「人员信息 › 状态变动」，办理后这里显示办理时间和相关待遇；已有历史资料可以在这里补录。",
                cx.theme(),
            ));
        }
        match &detail.departure {
            Some(departure) => {
                let what = format!("{} {}", departure.leave_on, departure.reason);
                let header = (!locked).then(|| {
                    line_actions("departure", RecordKind::Departure, departure.id, &what, cx)
                });
                let severance = departure.severance_amount_cents.map_or_else(
                    || "未登记".to_string(),
                    |cents| format!("{} 元", hr_domain::money::format_cents(cents)),
                );
                pane = pane
                    .child(widgets::section_header("离职", header, cx))
                    .child(
                        wide_section_list(width)
                            .child(
                                DescriptionItem::new("离职日期")
                                    .value(departure.leave_on.clone())
                                    .span(short),
                            )
                            .child(
                                DescriptionItem::new("离职原因")
                                    .value(departure.reason.clone())
                                    .span(rest),
                            )
                            .child(
                                DescriptionItem::new("经济补偿")
                                    .value(severance)
                                    .span(short),
                            )
                            .child(
                                DescriptionItem::new("补偿说明")
                                    .value(or_none(&departure.severance_note))
                                    .span(rest),
                            ),
                    );
            }
            None => {
                pane = pane.child(widgets::section_header(
                    "离职",
                    (!locked).then(|| add_button("departure", RecordKind::Departure, cx)),
                    cx,
                ));
            }
        }
        match &detail.early_retirement {
            Some(early) => {
                let what = format!("{} 起", early.start_on);
                let header = (!locked).then(|| {
                    line_actions(
                        "early-retirement",
                        RecordKind::EarlyRetirement,
                        early.id,
                        &what,
                        cx,
                    )
                });
                // WP33/WP34：内退信息表上的两个金额只是"办内退时的标准"；现在发多少由薪酬标准
                // 维护（点"去修改…"跳过去改），最近一次实发来自最近一期已封账的工资表。
                // 两个值各带一个编号和无障碍名称：界面测试靠它们确认数确实画出来了
                let employee_id = detail.row.id;
                let go_edit = inline_button("employee-early-go")
                    .label("去修改…")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.nav.go(Go::SalaryStandard(employee_id), window, cx)
                    }));
                let current_text = yuan_or_dash(detail.early_current_cents);
                let current_value = div()
                    .id("employee-early-current")
                    .aria_label(current_text.clone())
                    .test_support()
                    .h_flex()
                    .items_center()
                    .gap_1()
                    .child(current_text)
                    .child(go_edit);
                // 标签压在十个字以内（"内退时生活费（税前）"），配上 144px 的标签栏正好一行；
                // 标签里的"办内退时的"说明这两个数只是当时的标准，现在发多少看下一行
                let (early_short, early_rest) = early_spans(width);
                pane = pane
                    .child(widgets::section_header("内退", header, cx))
                    .child(
                        early_section_list(width)
                            .child(
                                DescriptionItem::new("开始日期")
                                    .value(early.start_on.clone())
                                    .span(early_short),
                            )
                            .child(
                                DescriptionItem::new("内退时生活费（税前）")
                                    .value(cents_text(early.allowance_before_tax_cents))
                                    .span(early_short),
                            )
                            .child(
                                DescriptionItem::new("内退时生活费（税后）")
                                    .value(cents_text(early.allowance_after_tax_cents))
                                    .span(early_short),
                            )
                            .child(
                                DescriptionItem::new("现行生活费")
                                    .value(current_value.into_any_element())
                                    .span(early_short),
                            )
                            .child(
                                DescriptionItem::new("最近一期实发")
                                    .value(
                                        div()
                                            .id("employee-early-last-net")
                                            .aria_label(yuan_or_dash(detail.early_last_net_cents))
                                            .test_support()
                                            .child(yuan_or_dash(detail.early_last_net_cents))
                                            .into_any_element(),
                                    )
                                    .span(early_rest),
                            ),
                    );
            }
            None => {
                pane = pane.child(widgets::section_header(
                    "内退",
                    (!locked)
                        .then(|| add_button("early-retirement", RecordKind::EarlyRetirement, cx)),
                    cx,
                ));
            }
        }
        // 复职过的人：复职之前各段的离职记录，日期新的在前；只是历史，不能改
        if !detail.past_departures.is_empty() {
            pane = pane.child(widgets::section_header("复职前的离职记录", None, cx));
            for record in &detail.past_departures {
                pane = pane.child(widgets::record_line(
                    format!("{} 离职", record.leave_on),
                    None,
                    format!(
                        "原因：{} · 经济补偿：{} · 补偿说明：{}",
                        record.reason,
                        cents_text(record.severance_amount_cents),
                        or_none(&record.severance_note)
                    ),
                    None,
                    cx,
                ));
            }
        }
        pane.into_any_element()
    }
}

/// 履历里一条可以撤销的变动后面的"撤销"按钮；`ix` 是它在详情履历里的序号（新的在前）。
fn change_undo_button(ix: usize, cx: &Context<EmployeesPage>) -> AnyElement {
    div()
        .h_flex()
        .items_center()
        .child(
            inline_danger_button(ElementId::from(format!("change-undo-{ix}")), cx)
                .label("撤销")
                .on_click(
                    cx.listener(move |this, _, window, cx| this.open_change_undo(ix, window, cx)),
                ),
        )
        .into_any_element()
}

/// 详情页签里的一条记录：它在库里的编号、标题、说明，以及标题后面的标签。
struct RecordLine {
    id: RecordId,
    title: String,
    text: String,
    tag: Option<Tag>,
}

/// 某一种记录在详情里的全部条目。
fn record_lines(kind: RecordKind, detail: &EmployeeDetail, cx: &App) -> Vec<RecordLine> {
    match kind {
        RecordKind::Contract => detail
            .contracts
            .iter()
            .map(|contract| {
                // 只有"现行"是服务层判定的；其余的不再细分（未生效、已到期看下面的说明文字）
                let tag = if contract.is_current {
                    status_tag(TagKind::Success, "现行", cx)
                } else {
                    status_tag(TagKind::Neutral, "非现行", cx)
                };
                RecordLine {
                    id: contract.id,
                    title: format!("{} · {}", contract.sequence, contract.contract_type),
                    text: contract.end_on.clone().map_or_else(
                        || format!("{} 起", contract.start_on),
                        |end| format!("{} 至 {end}", contract.start_on),
                    ),
                    tag: Some(tag),
                }
            })
            .collect(),
        RecordKind::Education => detail
            .education
            .iter()
            .map(|record| RecordLine {
                id: record.id,
                title: record.school.clone(),
                text: format!(
                    "{} · {} · {} · {}",
                    record.form, record.education, record.degree, record.major
                ),
                tag: None,
            })
            .collect(),
        RecordKind::Qualification => detail
            .qualifications
            .iter()
            .map(|record| RecordLine {
                id: record.id,
                title: record.name.clone(),
                text: format!(
                    "{} · {} · 取得于 {}",
                    record.category, record.level, record.obtained_on
                ),
                tag: None,
            })
            .collect(),
        RecordKind::Assessment => detail
            .assessments
            .iter()
            .map(|record| RecordLine {
                id: record.id,
                title: format!("{} 年度", record.year),
                text: format!("考核等次：{}", record.grade),
                tag: None,
            })
            .collect(),
        // 离职、内退在"离职内退"页签里按分区显示，不走这里
        RecordKind::Departure | RecordKind::EarlyRetirement => Vec::new(),
    }
}

/// 页签右上角的"新增 / 补录"按钮。
fn add_button(prefix: &str, kind: RecordKind, cx: &Context<EmployeesPage>) -> AnyElement {
    div()
        .h_flex()
        .items_center()
        .child(
            standard_button(ElementId::from(format!("record-add-{prefix}")))
                .label(kind.add_label())
                .on_click(
                    cx.listener(move |this, _, window, cx| this.open_record_add(kind, window, cx)),
                ),
        )
        .into_any_element()
}

/// 一条记录标题后面的"修改 / 作废"按钮。
///
/// `what` 是这条记录的一句话说明，作废时列进影响范围；`prefix` 用来说明两个按钮的元素编号。
fn line_actions(
    prefix: &str,
    kind: RecordKind,
    id: RecordId,
    what: &str,
    cx: &Context<EmployeesPage>,
) -> AnyElement {
    let what = what.to_string();
    div()
        .h_flex()
        .items_center()
        .gap_1()
        .flex_shrink_0()
        .child(
            inline_button(ElementId::from(format!("record-edit-{prefix}")))
                .label("修改")
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_record_edit(kind, id, window, cx)
                })),
        )
        .child(
            inline_danger_button(ElementId::from(format!("record-void-{prefix}")), cx)
                .label("作废")
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_record_void(kind, id, what.clone(), window, cx)
                })),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::columns_for;
    use gpui_kit::px;

    /// 标签栏 84px 的列表：约 584px 起一行排 3 对，约 768px 起 4 对，再宽也不超过 4 对。
    #[test]
    fn pairs_per_row_follow_the_pane_width() {
        assert_eq!(columns_for(px(280.), px(84.)), 2);
        assert_eq!(columns_for(px(583.), px(84.)), 2);
        assert_eq!(columns_for(px(584.), px(84.)), 3);
        assert_eq!(columns_for(px(767.), px(84.)), 3);
        assert_eq!(columns_for(px(768.), px(84.)), 4);
        assert_eq!(columns_for(px(2000.), px(84.)), 4);
    }

    /// 标签栏更宽（112px）的列表每一对占得更多，同样的宽度排得少。
    #[test]
    fn wide_labels_need_more_width_for_the_same_pairs_per_row() {
        assert_eq!(columns_for(px(667.), px(112.)), 2);
        assert_eq!(columns_for(px(668.), px(112.)), 3);
        assert_eq!(columns_for(px(879.), px(112.)), 3);
        assert_eq!(columns_for(px(880.), px(112.)), 4);
    }
}
