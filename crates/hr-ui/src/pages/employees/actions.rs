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
use super::retirement_plan::RetirementPlanForm;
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
            Ok((employee, None, options))
        });
        match materials {
            Ok((employee, photo, options)) => {
                let form = cx.new(|cx| EmployeeForm::new(&employee, photo, &options, window, cx));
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
                let photo = self
                    .service
                    .employee_photo(employee.id)
                    .ok()
                    .flatten()
                    .map(|stored| stored.photo);
                Ok((employee, photo, options))
            });
        match materials {
            Ok((employee, photo, options)) => {
                let form = cx.new(|cx| EmployeeForm::new(&employee, photo, &options, window, cx));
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
        self.open_retirement = None;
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
                // 光标跳到第一个出错的字段上，省得自己找
                form.update(cx, |form, cx| form.focus_first_problem(window, cx));
                return;
            }
        };
        // 照片还在后台处理就点保存的：等它处理完，不然这张照片不会跟着档案一起存进去
        if form.read(cx).photo_loading() {
            form.update(cx, |form, cx| {
                form.set_problem("照片还在处理，请等预览出来再保存".to_string(), cx)
            });
            return;
        }
        let mut employee = Employee::new(input);
        employee.id = EmployeeId(id);
        match self.service.save_employee(&mut employee) {
            Ok(()) => {
                // 照片跟着档案一起收尾：选了新图入库，清了就删掉。照片没换成不影响档案本身
                let photo_edit = form.read(cx).photo.clone();
                let photo_result = match photo_edit {
                    super::form::PhotoEdit::Untouched => Ok(()),
                    super::form::PhotoEdit::New { raw, .. } => {
                        self.service.set_employee_photo(employee.id, &raw)
                    }
                    super::form::PhotoEdit::Cleared => {
                        self.service.clear_employee_photo(employee.id)
                    }
                };
                if let Err(error) = photo_result {
                    // 档案已经保存：不关对话框，把照片的原因写在表单上，再点一次保存只补照片
                    form.update(cx, |form, cx| form.set_problem(error.to_string(), cx));
                    return;
                }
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
                form.update(cx, |form, cx| form.focus_first_problem(window, cx));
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
        // 作废可以撤销（使用者 2026-12-21 定），所以不再按"撤不回来"来写。
        // 第一条放在最上面配警示图标：名下已经有记录的人，十有八九是该办离职或退休而不是作废
        let history = self.service.employee_history_count(id).unwrap_or_default();
        let mut impact = Vec::new();
        if history.has_history() {
            impact.push(
                "这个人名下已经有合同、履历等记录。如果是办离职或退休，请点「办理状态变动」，不要作废。"
                    .to_string(),
            );
        }
        impact.push(format!(
            "作废后，{}（{}，{}）从员工列表和各张名册里消失。",
            detail.row.name, detail.row.employee_no, detail.row.department
        ));
        impact.push(
            "作废后可以撤销：在员工列表底部勾选「显示已作废的档案」，选中这个人，点「撤销作废」。"
                .to_string(),
        );
        impact.push(
            "档案和名下的合同、履历等记录都保留，撤销时原样恢复；作废期间工号或身份证号给了别人的，就撤销不了。"
                .to_string(),
        );
        impact.push("这次作废（含原因）会记进操作日志。".to_string());
        let form = cx.new(|cx| ReasonForm::new(impact, "例如：重复登记、录入错误", window, cx));
        let page = cx.entity();
        let form_to_confirm = form.clone();
        self.open_employee_form = None;
        self.open_record_form = None;
        self.open_reason = Some(form.clone());
        self.open_retirement = None;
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
                self.open_retirement = None;
                self.selected = None;
                self.revealed_id = None;
                self.after_change(window, cx);
                support::success(
                    "已作废这名员工的档案。作废错了可以在列表底部勾选「显示已作废的档案」撤销",
                    window,
                    cx,
                );
            }
            Err(error) => form.update(cx, |form, cx| form.set_problem(error.to_string(), cx)),
        }
    }

    /// 打开"撤销作废"的对话框：说明恢复之后的样子，要求填写原因（记进操作日志）。
    pub fn open_unvoid(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected else {
            support::warn("请先在左侧列表里单击要撤销作废的员工", window, cx);
            return;
        };
        let detail = match self.service.employee_detail(id) {
            Ok(Some(detail)) => detail,
            Ok(None) => {
                support::warn("这名员工不存在", window, cx);
                return;
            }
            Err(error) => {
                support::failure(error.to_string(), window, cx);
                return;
            }
        };
        if !detail.row.voided {
            support::warn("这份档案没有作废过，不用撤销", window, cx);
            return;
        }
        let impact = vec![
            format!(
                "撤销后，{}（{}，{}）重新出现在员工列表和各张名册里，工号不变。",
                detail.row.name, detail.row.employee_no, detail.row.department
            ),
            "名下的合同、履历等记录一直都在，原样恢复。".to_string(),
            "作废期间工号或身份证号已经给了别人的，这份档案不能撤销（工号不能改）。".to_string(),
            "这次撤销（含原因）会记进操作日志。".to_string(),
        ];
        let form = cx.new(|cx| ReasonForm::calm(impact, "例如：作废错了", window, cx));
        let page = cx.entity();
        let form_to_confirm = form.clone();
        self.open_employee_form = None;
        self.open_record_form = None;
        self.open_reason = Some(form.clone());
        self.open_retirement = None;
        form_dialog(
            "撤销作废",
            REASON_DIALOG_WIDTH,
            &form,
            ("employee-unvoid-confirm", "确认撤销作废", false),
            move |window, cx| {
                page.update(cx, |page, cx| {
                    page.unvoid_selected(&form_to_confirm, id, window, cx)
                });
            },
            window,
            cx,
        );
    }

    fn unvoid_selected(
        &mut self,
        form: &Entity<ReasonForm>,
        id: EmployeeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reason = form.read(cx).reason(cx);
        if reason.is_empty() {
            form.update(cx, |form, cx| {
                form.set_problem("请填写撤销作废的原因，原因会记进操作日志".to_string(), cx)
            });
            return;
        }
        match self.service.unvoid_employee(id, &reason) {
            Ok(()) => {
                window.close_dialog(cx);
                self.open_reason = None;
                self.open_retirement = None;
                // 这个人保持选中：详情从"已作废"变回正常的样子
                self.after_change(window, cx);
                support::success("已撤销作废，这名员工回到了员工列表", window, cx);
            }
            Err(error) => form.update(cx, |form, cx| form.set_problem(error.to_string(), cx)),
        }
    }

    // --- 撤销变动 -------------------------------------------------------------

    /// 打开"撤销这次变动"的对话框：履历页签第 `ix` 条（新的在前）后面的"撤销"按钮。
    /// 写明撤销后变回什么样，要求填写原因；只有最新的一条能撤销（按钮也只在它后面出现）。
    pub fn open_change_undo(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected else {
            support::warn("请先在左侧列表里单击员工", window, cx);
            return;
        };
        let detail = match self.service.employee_detail(id) {
            Ok(Some(detail)) => detail,
            Ok(None) => {
                support::warn("这名员工不存在", window, cx);
                return;
            }
            Err(error) => {
                support::failure(error.to_string(), window, cx);
                return;
            }
        };
        let Some(record) = detail.changes.get(ix) else {
            support::warn("这条变动记录不见了，请重新打开履历", window, cx);
            return;
        };
        let Some(undo) = &record.undo_description else {
            support::warn(
                "这次变动登记于升级之前，没有保存变动前的内容，不能撤销；需要的话按相反的方向再办一次",
                window,
                cx,
            );
            return;
        };
        if !record.can_undo {
            support::warn(
                "只能撤销最新的一次变动：后面又办过变动的，要先撤销后面的",
                window,
                cx,
            );
            return;
        }
        let impact = vec![
            format!(
                "撤销后，{}（{}）回到这次变动之前：{}。",
                detail.row.name, detail.row.employee_no, undo
            ),
            "这条履历标成「已撤销」留着，不删除；随这次变动登记的离职、内退信息一并作废。"
                .to_string(),
            "只能撤销最新的一次变动。".to_string(),
            "这次撤销（含原因）会记进操作日志。".to_string(),
        ];
        let form = cx.new(|cx| ReasonForm::calm(impact, "例如：办错了人、办错了日期", window, cx));
        let page = cx.entity();
        let form_to_confirm = form.clone();
        let change_id = record.id;
        self.open_employee_form = None;
        self.open_record_form = None;
        self.open_reason = Some(form.clone());
        self.open_retirement = None;
        form_dialog(
            "撤销这次变动",
            REASON_DIALOG_WIDTH,
            &form,
            ("change-undo-confirm", "确认撤销", false),
            move |window, cx| {
                page.update(cx, |page, cx| {
                    page.undo_change_confirmed(&form_to_confirm, change_id, window, cx)
                });
            },
            window,
            cx,
        );
    }

    fn undo_change_confirmed(
        &mut self,
        form: &Entity<ReasonForm>,
        change_id: hr_app::RecordId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reason = form.read(cx).reason(cx);
        if reason.is_empty() {
            form.update(cx, |form, cx| {
                form.set_problem("请填写撤销的原因，原因会记进操作日志".to_string(), cx)
            });
            return;
        }
        match self.service.undo_change(change_id, &reason) {
            Ok(_) => {
                window.close_dialog(cx);
                self.open_reason = None;
                self.open_retirement = None;
                self.after_change(window, cx);
                support::success("已撤销这次变动，档案恢复为变动之前", window, cx);
            }
            Err(error) => form.update(cx, |form, cx| form.set_problem(error.to_string(), cx)),
        }
    }

    // --- 退休计划 -------------------------------------------------------------

    /// 打开"设置退休计划"的对话框：基本信息页签"退休"一栏后面的按钮。
    /// 已作废的档案、已离职或退休的人不办理，点按钮时说明原因。
    pub fn open_retirement_plan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected else {
            support::warn("请先在左侧列表里单击员工", window, cx);
            return;
        };
        let detail = match self.service.employee_detail(id) {
            Ok(Some(detail)) => detail,
            Ok(None) => {
                support::warn("这名员工不存在", window, cx);
                return;
            }
            Err(error) => {
                support::failure(error.to_string(), window, cx);
                return;
            }
        };
        if detail.row.voided {
            support::warn(
                "这份档案已经作废，不能修改；要继续用请先撤销作废",
                window,
                cx,
            );
            return;
        }
        if !hr_domain::status_flow::adjustment_allowed(&detail.row.status_code) {
            support::warn("已离职、退休或未正式入职的人员不办理退休计划", window, cx);
            return;
        }
        let form = cx.new(|cx| RetirementPlanForm::new(&detail.retirement, window, cx));
        let page = cx.entity();
        let form_to_save = form.clone();
        self.open_employee_form = None;
        self.open_record_form = None;
        self.open_reason = None;
        self.open_retirement = Some(form.clone());
        form_dialog(
            "设置退休计划",
            REASON_DIALOG_WIDTH,
            &form,
            ("retire-plan-save", "保存", false),
            move |window, cx| {
                page.update(cx, |page, cx| {
                    page.save_retirement_plan(&form_to_save, id, window, cx)
                });
            },
            window,
            cx,
        );
    }

    fn save_retirement_plan(
        &mut self,
        form: &Entity<RetirementPlanForm>,
        id: EmployeeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(plan) = form.update(cx, |form, cx| form.plan(cx)) else {
            // 日期写得认不出来：问题已经记在表单里，画在出错的字段下面
            cx.notify();
            return;
        };
        match self.service.set_retirement_plan(id, &plan) {
            Ok(()) => {
                window.close_dialog(cx);
                self.open_retirement = None;
                self.after_change(window, cx);
                support::success("已保存退休计划，到期提醒按它算", window, cx);
            }
            Err(error) => form.update(cx, |form, cx| form.set_problem(error.to_string(), cx)),
        }
    }

    /// 此刻打开着的"设置退休计划"对话框（界面测试用）。
    pub fn retirement_form(&self) -> Option<&Entity<RetirementPlanForm>> {
        self.open_retirement.as_ref()
    }

    /// 选中员工详情里"退休"一栏的文字（界面测试用）：类别、法定退休日期、计划退休日期、确认日期、备注。
    pub fn retirement_lines(&self) -> Option<Vec<(String, String)>> {
        let id = self.selected?;
        let detail = self.service.employee_detail(id).ok()??;
        Some(super::panes::retirement_lines(&detail))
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

    /// 把一张图当作"刚选的新照片"交给此刻打开的登记表单（界面测试用）：选文件、粘贴最后都走这一步，
    /// 无头测试里系统的"打开"对话框等于没选到，所以从这里给。
    pub fn give_photo(&mut self, bytes: Vec<u8>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(form) = &self.open_employee_form {
            form.update(cx, |form, cx| {
                form.set_new_photo(bytes, "照片没换成", window, cx)
            });
        }
    }

    /// 此刻打开的登记表单里照片预览的字节（界面测试用）；没有图可预览时是 `None`。
    pub fn photo_preview(&self, cx: &App) -> Option<Vec<u8>> {
        self.open_employee_form
            .as_ref()
            .and_then(|form| form.read(cx).preview_photo())
    }

    /// 此刻打开的登记表单里照片区下面那条说明（界面测试用）：照片没选成的原因；没有就是 `None`。
    pub fn photo_note(&self, cx: &App) -> Option<String> {
        self.open_employee_form
            .as_ref()
            .and_then(|form| form.read(cx).photo_note())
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

    /// 此刻打开的登记表单里某个字段填的内容（界面测试用）：文字和日期栏是输入框里的文字，
    /// 下拉是选中项的名称。
    pub fn field_text(&self, field: &'static str, cx: &App) -> Option<String> {
        self.open_employee_form
            .as_ref()
            .and_then(|form| form.read(cx).field_text(field, cx))
    }

    /// 此刻打开的登记表单里某个字段的识别核对提醒（界面测试用）。
    pub fn hint_of(&self, field: &'static str, cx: &App) -> Option<String> {
        self.open_employee_form
            .as_ref()
            .and_then(|form| form.read(cx).hint_of(&[field]).map(str::to_string))
    }

    /// 识别入职表的整体说明（界面测试用）。
    pub fn recognition_notes(&self, cx: &App) -> Vec<String> {
        self.open_employee_form
            .as_ref()
            .map(|form| form.read(cx).recognition_notes().to_vec())
            .unwrap_or_default()
    }

    /// 把一份识别结果填进此刻打开的登记表单（界面测试用）。
    pub fn apply_recognition(
        &mut self,
        recognized: &hr_app::ocr::Recognition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(form) = &self.open_employee_form {
            form.update(cx, |form, cx| {
                form.apply_recognition(recognized, window, cx)
            });
        }
    }

    /// 识别一张入职表照片、把结果填进此刻打开的登记表单（界面测试用，不走"选文件"对话框）。
    pub fn recognize_form_photo(
        &mut self,
        bytes: Vec<u8>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(form) = &self.open_employee_form {
            form.update(cx, |form, cx| form.recognize_form_photo(bytes, window, cx));
        }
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

    /// 打开着的确认对话框（作废、撤销作废、撤销变动）里列出的影响范围（界面测试用）。
    pub fn reason_impact(&self, cx: &App) -> Vec<String> {
        self.open_reason
            .as_ref()
            .map(|form| form.read(cx).impact())
            .unwrap_or_default()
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
