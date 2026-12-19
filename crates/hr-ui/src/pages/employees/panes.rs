//! 员工详情面板各页签的内容：基本信息，合同 / 教育 / 职称 / 考核的记录列表，履历，离职内退。
//!
//! 这里只把服务层给的详情摆出来，不判断业务；每条记录后面的按钮调用 `record_actions`
//! 里的操作，身份证号的"显示 / 隐藏"调用 `actions`。

use gpui_kit::component::description_list::{DescriptionItem, DescriptionList};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme, StyledExt};
use gpui_kit::{
    AnyElement, Context, ElementId, InteractiveElement, IntoElement, ParentElement, Styled,
    TestSupportExt, div, px,
};

use hr_app::{EmployeeDetail, RecordId};

use super::records::RecordKind;
use super::{DetailTab, EmployeesPage, cents_text, muted_note, or_none};
use crate::metrics::{inline_button, inline_danger_button, standard_button};
use crate::widgets;

/// 一段"名称: 值"列表：窄面板里每行放两项，标签在左、值在右，不画边框。
fn section_list() -> DescriptionList {
    DescriptionList::horizontal()
        .columns(2)
        .label_width(px(84.))
        .bordered(false)
}

impl EmployeesPage {
    /// 详情面板当前页签的内容。最外层带页签编号，界面测试靠它确认页签确实切换了。
    pub(super) fn render_detail_pane(
        &self,
        detail: &EmployeeDetail,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane = match self.active_tab {
            DetailTab::Basic => self.render_basic(detail, cx),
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
            DetailTab::Leave => self.render_leave(detail, cx),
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
    fn render_basic(&self, detail: &EmployeeDetail, cx: &mut Context<Self>) -> AnyElement {
        let row = &detail.row;
        let theme = cx.theme().clone();
        // 申请查看过才显示完整号码，平时是掩码
        let revealed = self.revealed_id_number().is_some();
        let id_number = self
            .revealed_id_number()
            .map_or_else(|| detail.id_number_masked.clone(), str::to_string);
        // 政治面貌、身份证号占满一整行，免得折行
        let identity = section_list()
            .child(DescriptionItem::new("性别").value(row.gender.clone()))
            .child(DescriptionItem::new("民族").value(detail.ethnicity.clone()))
            .child(DescriptionItem::new("籍贯").value(detail.native_place.clone()))
            .child(DescriptionItem::new("出生日期").value(detail.birth_date.clone()))
            .child(
                DescriptionItem::new("政治面貌")
                    .value(detail.political_status.clone())
                    .span(2),
            )
            .child(DescriptionItem::new("身份证号").value(id_number).span(2));
        let id_note = if revealed {
            "完整号码只显示到换人或点「隐藏」为止。"
        } else {
            "平时只显示掩码；查看完整号码会记进操作日志。"
        };
        let id_toggle = if revealed {
            inline_button("employee-id-hide")
                .label("隐藏")
                .on_click(cx.listener(|this, _, _, cx| this.hide_id_number(cx)))
        } else {
            inline_button("employee-id-show")
                .label("显示")
                .on_click(cx.listener(|this, _, window, cx| this.reveal_id_number(window, cx)))
        };
        // 合同到期日只照实显示；"提前多少天提醒"在到期提醒页按系统参数算
        let service_dates = section_list()
            .child(DescriptionItem::new("参加工作时间").value(detail.work_start_on.clone()))
            .child(DescriptionItem::new("进入上级体系").value(detail.system_start_on.clone()))
            .child(DescriptionItem::new("进入本公司").value(row.joined_company_on.clone()))
            .child(DescriptionItem::new("劳动合同到期").value(row.contract.display()));
        let contact = section_list()
            .child(
                DescriptionItem::new("联系地址")
                    .value(detail.address.clone())
                    .span(2),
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
                    .span(2),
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
                        div()
                            .mt_2()
                            .h_flex()
                            .items_center()
                            .gap_2()
                            .child(id_toggle)
                            .child(
                                div()
                                    .text_xs()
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
            .into_any_element()
    }

    /// 合同、教育、职称、考核四个页签：右上角一个"新增"按钮，下面一列记录，每条可以修改、作废。
    fn render_records(
        &self,
        detail: &EmployeeDetail,
        kind: RecordKind,
        empty_text: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut pane = div().v_flex().child(widgets::section_header(
            kind.label(),
            Some(add_button(kind.key(), kind, cx)),
            cx,
        ));
        let lines = record_lines(kind, detail);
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
            let actions = line_actions(&prefix, kind, id, &text, tag, cx);
            widgets::record_line(title, text, Some(actions), cx)
        }))
        .into_any_element()
    }

    /// "履历"页签：由系统在办理状态变动时写入，这里只能查看；要办变动点右上角的按钮。
    fn render_changes(&self, detail: &EmployeeDetail, cx: &mut Context<Self>) -> AnyElement {
        let go = div().h_flex().items_center().child(
            standard_button("record-go-status")
                .label("去办理")
                .on_click(cx.listener(|this, _, window, cx| this.go_status_change(window, cx))),
        );
        let mut pane = div().v_flex().child(widgets::section_header(
            "变动履历",
            Some(go.into_any_element()),
            cx,
        ));
        if detail.changes.is_empty() {
            pane = pane.child(muted_note(
                "还没有变动记录。入职、调岗、离职、内退等在「状态变动」办理之后，这里按时间列出每次变动。",
                cx.theme(),
            ));
        }
        pane.children(detail.changes.iter().map(|record| {
            widgets::record_line(
                record.title.clone(),
                format!(
                    "{} · {} · 经办人：{}",
                    record.date, record.description, record.operator
                ),
                None,
                cx,
            )
        }))
        .into_any_element()
    }

    /// "离职内退"页签：补录、更正离职和内退信息；正常办理请到「状态变动」。
    fn render_leave(&self, detail: &EmployeeDetail, cx: &mut Context<Self>) -> AnyElement {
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
                let header = line_actions(
                    "departure",
                    RecordKind::Departure,
                    departure.id,
                    &what,
                    None,
                    cx,
                );
                let severance = departure.severance_amount_cents.map_or_else(
                    || "未登记".to_string(),
                    |cents| format!("{} 元", hr_domain::money::format_cents(cents)),
                );
                pane = pane
                    .child(widgets::section_header("离职", Some(header), cx))
                    .child(
                        section_list()
                            .child(
                                DescriptionItem::new("离职日期").value(departure.leave_on.clone()),
                            )
                            .child(DescriptionItem::new("离职原因").value(departure.reason.clone()))
                            .child(DescriptionItem::new("经济补偿").value(severance).span(2))
                            .child(
                                DescriptionItem::new("补偿说明")
                                    .value(or_none(&departure.severance_note))
                                    .span(2),
                            ),
                    );
            }
            None => {
                pane = pane.child(widgets::section_header(
                    "离职",
                    Some(add_button("departure", RecordKind::Departure, cx)),
                    cx,
                ));
            }
        }
        match &detail.early_retirement {
            Some(early) => {
                let what = format!("{} 起", early.start_on);
                let header = line_actions(
                    "early-retirement",
                    RecordKind::EarlyRetirement,
                    early.id,
                    &what,
                    None,
                    cx,
                );
                pane = pane
                    .child(widgets::section_header("内退", Some(header), cx))
                    .child(
                        section_list()
                            .child(DescriptionItem::new("开始日期").value(early.start_on.clone()))
                            .child(
                                DescriptionItem::new("月生活费（税前）")
                                    .value(cents_text(early.allowance_before_tax_cents)),
                            )
                            .child(
                                DescriptionItem::new("月生活费（税后）")
                                    .value(cents_text(early.allowance_after_tax_cents)),
                            ),
                    );
            }
            None => {
                pane = pane.child(widgets::section_header(
                    "内退",
                    Some(add_button(
                        "early-retirement",
                        RecordKind::EarlyRetirement,
                        cx,
                    )),
                    cx,
                ));
            }
        }
        pane.into_any_element()
    }
}

/// 详情页签里的一条记录：它在库里的编号、标题、说明，以及标题后面的标签。
struct RecordLine {
    id: RecordId,
    title: String,
    text: String,
    tag: Option<Tag>,
}

/// 某一种记录在详情里的全部条目。
fn record_lines(kind: RecordKind, detail: &EmployeeDetail) -> Vec<RecordLine> {
    match kind {
        RecordKind::Contract => detail
            .contracts
            .iter()
            .map(|contract| {
                // 只有"现行"是服务层判定的；其余的不再细分（未生效、已到期看下面的说明文字）
                let tag = if contract.is_current {
                    Tag::success().child("现行")
                } else {
                    Tag::secondary().child("非现行")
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

/// 一条记录标题后面的标签和"修改 / 作废"按钮。
///
/// `what` 是这条记录的一句话说明，作废时列进影响范围；`prefix` 用来说明两个按钮的元素编号。
fn line_actions(
    prefix: &str,
    kind: RecordKind,
    id: RecordId,
    what: &str,
    tag: Option<Tag>,
    cx: &Context<EmployeesPage>,
) -> AnyElement {
    let what = what.to_string();
    div()
        .h_flex()
        .items_center()
        .gap_1()
        .flex_shrink_0()
        .children(tag)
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
