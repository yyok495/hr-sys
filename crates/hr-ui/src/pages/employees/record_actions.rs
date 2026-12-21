//! 员工详情各页签里记录的新增、修改、作废：劳动合同、教育背景、职称资格、年度考核、
//! 离职信息、内退信息。
//!
//! 表单在 `records`；保存和作废都经服务层，服务层按字段报回的问题写回表单就地显示。
//! 作废撤不回来：先逐条列出影响范围二次确认，并要求填写原因。

use gpui_kit::component::WindowExt;
use gpui_kit::{AppContext, Context, Entity, Window, px};

use hr_app::{AppError, RecordId};
use hr_domain::model::codes;

use super::EmployeesPage;
use super::actions::REASON_DIALOG_WIDTH;
use super::records::{RecordForm, RecordKind, RecordOptions};
use crate::support::{self, ReasonForm, form_dialog};

/// 记录表单对话框的宽度：两栏。
const RECORD_FORM_WIDTH: gpui_kit::Pixels = px(700.);

impl EmployeesPage {
    /// 打开"新增一条记录"的对话框（页签右上角的按钮）。
    pub fn open_record_add(
        &mut self,
        kind: RecordKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.selected else {
            support::warn("请先在左侧列表里单击员工", window, cx);
            return;
        };
        match self.record_options() {
            Ok(options) => {
                let form = cx.new(|cx| RecordForm::new(kind, id, None, &options, window, cx));
                self.open_record_form(kind.add_label().to_string(), form, window, cx);
            }
            Err(error) => support::failure(error.to_string(), window, cx),
        }
    }

    /// 打开"修改这条记录"的对话框。
    pub fn open_record_edit(
        &mut self,
        kind: RecordKind,
        record_id: RecordId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.selected else {
            support::warn("请先在左侧列表里单击员工", window, cx);
            return;
        };
        let detail = match self.service.employee_detail(id) {
            Ok(Some(detail)) => detail,
            Ok(None) => {
                support::warn("这名员工不存在，可能已经被作废", window, cx);
                return;
            }
            Err(error) => {
                support::failure(error.to_string(), window, cx);
                return;
            }
        };
        let Some(current) = kind.find(&detail, record_id) else {
            support::warn("这条记录已经不在了，可能已经被作废", window, cx);
            return;
        };
        match self.record_options() {
            Ok(options) => {
                let form =
                    cx.new(|cx| RecordForm::new(kind, id, Some(current), &options, window, cx));
                self.open_record_form(format!("修改{}", kind.label()), form, window, cx);
            }
            Err(error) => support::failure(error.to_string(), window, cx),
        }
    }

    /// 打开"作废这条记录"的对话框；`what` 是这条记录的一句话说明，列在影响范围里。
    pub fn open_record_void(
        &mut self,
        kind: RecordKind,
        record_id: RecordId,
        what: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let form = cx.new(|cx| {
            ReasonForm::new(
                kind.void_impact(&what),
                "例如：登记错了、重复登记",
                window,
                cx,
            )
        });
        self.open_employee_form = None;
        self.open_record_form = None;
        self.open_reason = Some(form.clone());
        self.open_retirement = None;
        let page = cx.entity();
        let form_to_confirm = form.clone();
        form_dialog(
            format!("作废{}", kind.label()),
            REASON_DIALOG_WIDTH,
            &form,
            ("record-void-confirm", "确认作废", true),
            move |window, cx| {
                page.update(cx, |page, cx| {
                    page.void_record(&form_to_confirm, kind, record_id, window, cx)
                });
            },
            window,
            cx,
        );
    }

    fn open_record_form(
        &mut self,
        title: String,
        form: Entity<RecordForm>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_employee_form = None;
        self.open_record_form = Some(form.clone());
        self.open_reason = None;
        self.open_retirement = None;
        let page = cx.entity();
        let form_to_save = form.clone();
        form_dialog(
            title,
            RECORD_FORM_WIDTH,
            &form,
            ("record-save", "保存", false),
            move |window, cx| {
                page.update(cx, |page, cx| {
                    page.save_record_form(&form_to_save, window, cx)
                });
            },
            window,
            cx,
        );
    }

    /// 保存记录表单。填的内容有问题时把原因写回表单就地显示，对话框不关。
    fn save_record_form(
        &mut self,
        form: &Entity<RecordForm>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kind = form.read(cx).kind();
        let record = match form.read(cx).record(cx) {
            Ok(record) => record,
            Err(errors) => {
                form.update(cx, |form, cx| form.set_local_errors(errors, cx));
                return;
            }
        };
        match kind.save(record, &self.service) {
            Ok(()) => {
                window.close_dialog(cx);
                self.open_record_form = None;
                self.after_change(window, cx);
                support::success(format!("已保存这条{}", kind.label()), window, cx);
            }
            // 服务层按字段报回的问题：写回表单
            Err(AppError::Issues(issues)) => {
                form.update(cx, |form, cx| form.set_issues(issues, cx));
            }
            Err(error) => form.update(cx, |form, cx| form.set_problem(error.to_string(), cx)),
        }
    }

    fn void_record(
        &mut self,
        form: &Entity<ReasonForm>,
        kind: RecordKind,
        record_id: RecordId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reason = form.read(cx).reason(cx);
        if reason.is_empty() {
            form.update(cx, |form, cx| {
                form.set_problem("请填写作废原因，原因会记进操作日志".to_string(), cx)
            });
            return;
        }
        match kind.void(&self.service, record_id, &reason) {
            Ok(()) => {
                window.close_dialog(cx);
                self.open_reason = None;
                self.open_retirement = None;
                self.after_change(window, cx);
                support::success(format!("已作废这条{}", kind.label()), window, cx);
            }
            Err(error) => form.update(cx, |form, cx| form.set_problem(error.to_string(), cx)),
        }
    }

    /// 记录表单里各个下拉的选项：启用的字典取值。
    fn record_options(&self) -> Result<RecordOptions, AppError> {
        let dict = |code: &str| self.service.dict_options(code);
        Ok(RecordOptions {
            contract_types: dict(codes::dict::CONTRACT_TYPE)?,
            education_modes: dict(codes::dict::EDUCATION_MODE)?,
            education_levels: dict(codes::dict::EDUCATION_LEVEL)?,
            degrees: dict(codes::dict::DEGREE)?,
            qualification_kinds: dict(codes::dict::QUALIFICATION_KIND)?,
            title_levels: dict(codes::dict::TITLE_LEVEL)?,
            assessment_grades: dict(codes::dict::ASSESSMENT_GRADE)?,
            departure_reasons: dict(codes::dict::DEPARTURE_REASON)?,
        })
    }
}
