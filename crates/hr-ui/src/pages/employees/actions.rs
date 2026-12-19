//! 员工档案页的写操作：登记、修改、作废员工档案，查看完整身份证号。
//!
//! 全部经服务层办理。服务层按字段报回的问题写回表单就地显示；作废撤不回来，
//! 先列出影响范围二次确认，并要求填写原因。各页签记录的新增、修改、作废在 `record_actions`。

use gpui_kit::component::WindowExt;
use gpui_kit::{App, AppContext, Context, Entity, Window, px};

use hr_app::{AppError, Employee, EmployeeId, ItemStatus};
use hr_domain::model::codes;

use super::EmployeesPage;
use super::form::{EmployeeForm, FormOptions};
use crate::support::{self, Bridge, Go, OrgOptions, ReasonForm, form_dialog, listed, with_current};

/// 员工表单对话框的宽度：三栏，每栏放得下一个下拉和它下面的提示。
const EMPLOYEE_FORM_WIDTH: gpui_kit::Pixels = px(920.);
/// 作废对话框的宽度。
pub(super) const REASON_DIALOG_WIDTH: gpui_kit::Pixels = px(560.);

impl EmployeesPage {
    /// 外壳建好之后登记跳转通道：页面里"去状态变动"这类按钮经过它。
    pub fn connect_shell(&mut self, bridge: Bridge) {
        self.nav.connect(bridge);
    }

    // --- 登记、修改、作废 -------------------------------------------------------

    /// 打开"登记新员工"的对话框（列表右上角的按钮）。
    pub fn open_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let materials = self.service.new_employee().and_then(|employee| {
            let options = self.form_options(&employee)?;
            Ok((employee, options))
        });
        match materials {
            Ok((employee, options)) => {
                let form = cx.new(|cx| EmployeeForm::new(&employee, &options, window, cx));
                self.open_employee_form("登记新员工", form, window, cx);
            }
            Err(error) => support::failure(error.to_string(), window, cx),
        }
    }

    /// 打开"修改员工档案"的对话框，改当前选中的这个人。
    pub fn open_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected else {
            support::warn("请先在左侧列表里单击要修改的员工", window, cx);
            return;
        };
        let materials = self
            .service
            .employee(id)
            .and_then(|found| {
                found.ok_or_else(|| AppError::message("这名员工不存在，可能已经被作废"))
            })
            .and_then(|employee| {
                let options = self.form_options(&employee)?;
                Ok((employee, options))
            });
        match materials {
            Ok((employee, options)) => {
                let form = cx.new(|cx| EmployeeForm::new(&employee, &options, window, cx));
                self.open_employee_form("修改员工档案", form, window, cx);
            }
            Err(error) => support::failure(error.to_string(), window, cx),
        }
    }

    fn open_employee_form(
        &mut self,
        title: &'static str,
        form: Entity<EmployeeForm>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = cx.entity();
        let form_to_save = form.clone();
        self.open_employee_form = Some(form.clone());
        self.open_record_form = None;
        self.open_reason = None;
        form_dialog(
            title,
            EMPLOYEE_FORM_WIDTH,
            &form,
            ("employee-save", "保存", false),
            move |window, cx| {
                page.update(cx, |page, cx| {
                    page.save_employee_form(&form_to_save, window, cx)
                });
            },
            window,
            cx,
        );
    }

    /// 保存员工表单。填的内容有问题时把原因写回表单就地显示，对话框不关。
    fn save_employee_form(
        &mut self,
        form: &Entity<EmployeeForm>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let parsed = {
            let form = form.read(cx);
            form.input(cx).map(|input| (form.id, input))
        };
        let (id, input) = match parsed {
            Ok(found) => found,
            Err(errors) => {
                form.update(cx, |form, cx| form.set_local_errors(errors, cx));
                return;
            }
        };
        let mut employee = Employee::new(input);
        employee.id = EmployeeId(id);
        match self.service.save_employee(&mut employee) {
            Ok(()) => {
                window.close_dialog(cx);
                self.open_employee_form = None;
                let name = employee.input.name.clone();
                self.selected = Some(employee.id);
                self.revealed_id = None;
                self.after_change(window, cx);
                support::success(
                    format!(
                        "{}{name}（{}）",
                        if id == 0 { "已登记 " } else { "已保存 " },
                        employee.input.employee_no
                    ),
                    window,
                    cx,
                );
            }
            // 服务层按字段报回的问题：写回表单
            Err(AppError::Issues(issues)) => {
                form.update(cx, |form, cx| form.set_issues(issues, cx));
            }
            Err(error) => form.update(cx, |form, cx| form.set_problem(error.to_string(), cx)),
        }
    }

    /// 打开"作废员工"的对话框：先列出影响范围，再要求填写原因。
    pub fn open_void(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected else {
            support::warn("请先在左侧列表里单击要作废的员工", window, cx);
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
        let impact = vec![
            format!(
                "作废后，{}（{}，{}）从员工列表和各张名册里消失。",
                detail.row.name, detail.row.employee_no, detail.row.department
            ),
            "档案和名下的合同、履历等记录仍保留在数据库里，只是打了作废标记；工号和身份证号可以给别的人再用。".to_string(),
            "作废撤不回来：确属误作废时，只能从作废之前的备份恢复。".to_string(),
            "这次作废（含原因）会记进操作日志。".to_string(),
        ];
        let form = cx.new(|cx| ReasonForm::new(impact, "例如：重复登记、录入错误", window, cx));
        let page = cx.entity();
        let form_to_confirm = form.clone();
        self.open_employee_form = None;
        self.open_record_form = None;
        self.open_reason = Some(form.clone());
        form_dialog(
            "作废员工",
            REASON_DIALOG_WIDTH,
            &form,
            ("employee-void-confirm", "确认作废", true),
            move |window, cx| {
                page.update(cx, |page, cx| {
                    page.void_selected(&form_to_confirm, id, window, cx)
                });
            },
            window,
            cx,
        );
    }

    fn void_selected(
        &mut self,
        form: &Entity<ReasonForm>,
        id: EmployeeId,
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
        match self.service.void_employee(id, &reason) {
            Ok(()) => {
                window.close_dialog(cx);
                self.open_reason = None;
                self.selected = None;
                self.revealed_id = None;
                self.after_change(window, cx);
                support::success("已作废这名员工的档案", window, cx);
            }
            Err(error) => form.update(cx, |form, cx| form.set_problem(error.to_string(), cx)),
        }
    }

    // --- 身份证号 -------------------------------------------------------------

    /// 点"显示"：先说明会记日志，确认后才取出完整号码。
    pub fn reveal_id_number(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected else {
            return;
        };
        let name = match self.service.employee_detail(id) {
            Ok(Some(detail)) => detail.row.name,
            Ok(None) => return,
            Err(error) => {
                support::failure(error.to_string(), window, cx);
                return;
            }
        };
        let page = cx.entity();
        support::confirm(
            "查看完整身份证号",
            vec![
                format!("将显示 {name} 的完整身份证号。"),
                "这次查看会记进操作日志（谁、何时、查看了谁）。".to_string(),
                "号码显示在详情里，点「隐藏」或者换一个人之后不再显示。".to_string(),
            ],
            "显示",
            false,
            move |window, cx| page.update(cx, |page, cx| page.show_id_number(id, window, cx)),
            window,
            cx,
        );
    }

    fn show_id_number(&mut self, id: EmployeeId, window: &mut Window, cx: &mut Context<Self>) {
        match self.service.reveal_id_number(id) {
            Ok(number) => {
                self.revealed_id = Some((id, number));
                cx.notify();
            }
            Err(error) => support::failure(error.to_string(), window, cx),
        }
    }

    /// 点"隐藏"：详情里不再显示完整号码。
    pub fn hide_id_number(&mut self, cx: &mut Context<Self>) {
        self.revealed_id = None;
        cx.notify();
    }

    /// 此刻显示在详情里的完整身份证号；没有申请查看或是别的人时是 `None`（界面测试用）。
    pub fn revealed_id_number(&self) -> Option<&str> {
        self.revealed_id
            .as_ref()
            .filter(|(id, _)| Some(*id) == self.selected)
            .map(|(_, number)| number.as_str())
    }

    /// 详情里"办理状态变动"：请外壳切到状态变动页，并带上这个人。
    pub fn go_status_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.selected {
            self.nav.go(Go::StatusChange(id), window, cx);
        }
    }

    // --- 界面测试用的入口 ---------------------------------------------------------

    /// 往此刻打开的表单里填一项（界面测试用）：`field` 是校验时用的字段名，下拉按编码选中。
    pub fn fill(
        &mut self,
        field: &'static str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(form) = &self.open_employee_form {
            form.update(cx, |form, cx| form.fill(field, value, window, cx));
            return;
        }
        if let Some(form) = &self.open_record_form {
            form.update(cx, |form, cx| form.fill(field, value, window, cx));
        }
    }

    /// 此刻打开的表单里某个字段的问题说明（界面测试用）。
    pub fn problem_of(&self, field: &'static str, cx: &App) -> Option<String> {
        self.open_employee_form
            .as_ref()
            .and_then(|form| form.read(cx).problem_of(field))
            .or_else(|| {
                self.open_record_form
                    .as_ref()
                    .and_then(|form| form.read(cx).problem_of(field))
            })
    }

    /// 此刻打开的登记表单里某个字段的当前文字（界面测试用）。
    pub fn form_text(&self, field: &'static str, cx: &App) -> Option<String> {
        self.open_employee_form
            .as_ref()
            .and_then(|form| form.read(cx).text_of(field, cx))
    }

    /// 此刻打开的表单最下面那条不属于某个字段的问题（界面测试用）。
    pub fn form_problem(&self, cx: &App) -> Option<String> {
        self.open_employee_form
            .as_ref()
            .and_then(|form| form.read(cx).general_problem())
            .or_else(|| {
                self.open_record_form
                    .as_ref()
                    .and_then(|form| form.read(cx).general_problem())
            })
    }

    /// 往作废（确认）对话框的原因框里写字（界面测试用）。
    pub fn fill_reason(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(form) = &self.open_reason {
            form.update(cx, |form, cx| form.set_reason(text, window, cx));
        }
    }

    /// 作废（确认）对话框里此刻的问题说明（界面测试用）。
    pub fn reason_problem(&self, cx: &App) -> Option<String> {
        self.open_reason
            .as_ref()
            .and_then(|form| form.read(cx).problem())
    }

    // --- 表单要用的选项 ---------------------------------------------------------

    /// 员工表单里各个下拉的选项。
    ///
    /// 单位、部门、职务、职级只列启用的；不过这个人现在用的那一项即使已经停用也要列进去
    /// （标上"已停用"），否则下拉里找不到它，一保存就被当成清空了。
    fn form_options(&self, employee: &Employee) -> Result<FormOptions, AppError> {
        let dict = |code: &str| self.service.dict_options(code);
        let org = OrgOptions::load(&self.service, &employee.input)?;
        let unit = employee.input.unit_id.map(|id| id.0.to_string());
        let units = with_current(
            listed(self.service.units()?, |unit| {
                (
                    unit.id.0.to_string(),
                    unit.name,
                    unit.status == ItemStatus::Active,
                )
            }),
            unit.as_deref(),
        );
        Ok(FormOptions {
            gender: dict(codes::dict::GENDER)?,
            ethnicity: dict(codes::dict::ETHNICITY)?,
            political_status: dict(codes::dict::POLITICAL_STATUS)?,
            id_types: dict(codes::dict::ID_TYPE)?,
            relationships: dict(codes::dict::CONTACT_RELATIONSHIP)?,
            statuses: dict(codes::dict::EMPLOYMENT_STATUS)?,
            categories: org.categories,
            units,
            departments: org.departments,
            positions: org.positions,
            grades: org.grades,
        })
    }
}
