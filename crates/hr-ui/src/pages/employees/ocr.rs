//! 登记新员工表单最上面的"识别入职表"：员工手填的《入职信息表》拍张照，认出来的内容填进表单。
//!
//! 识别要几秒钟，放在后台线程做，期间界面照常能用。识别只是预填，不绕过任何检查：把握不够大的项
//! 在自己那一栏下面挂一句橙色提醒（那一栏的内容一改就消失），整体说明留在这一块里，
//! 保存时照常走表单和服务层的校验。

use gpui_kit::component::Disableable as _;
use gpui_kit::component::alert::{Alert, AlertVariant};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme, Sizable, StyledExt};
use gpui_kit::{
    Context, InteractiveElement, IntoElement, ParentElement, Styled, TestSupportExt, Window, div,
};

use hr_app::ocr::{Field, Recognition};

use super::form::{EmployeeForm, clipboard_image};
use crate::metrics;

/// "识别入职表"这一块的状态。
#[derive(Debug, Default)]
pub(super) struct FormRecognition {
    /// 正在识别（后台线程）。
    running: bool,
    /// 识别的整体说明，第一句是填进去了几项；还没识别过是空的。
    notes: Vec<String>,
    /// 有要人重点看的地方：把握不够大的项，或者认出来的内容对不上下拉。
    attention: bool,
    /// 识别没做成的原因。
    problem: Option<String>,
    /// 填进去了、要提醒核对的项（字段的主名，说明）。
    hints: Vec<(&'static str, String)>,
}

/// 提醒挂在字段的主名上；下拉在校验里有两个名字（"category" / "category_code"），都算同一个字段。
fn same_field(hint_key: &str, field: &str) -> bool {
    hint_key == field
        || matches!(
            (hint_key, field),
            ("category_code", "category")
                | ("department", "department_id")
                | ("position", "position_id")
        )
}

impl EmployeeForm {
    /// 某个字段此刻的核对提醒；`fields` 是它在校验里用到的名字（下拉有两个）。
    pub(super) fn hint_of(&self, fields: &[&str]) -> Option<&str> {
        self.ocr
            .hints
            .iter()
            .find(|(key, _)| fields.iter().any(|field| same_field(key, field)))
            .map(|(_, hint)| hint.as_str())
    }

    /// 某个字段的内容改了：它的提醒用不上了（使用者已经看过、动手改了）。有东西可清才重画。
    pub(super) fn clear_hint(&mut self, field: &str, cx: &mut Context<Self>) {
        let before = self.ocr.hints.len();
        self.ocr.hints.retain(|(key, _)| !same_field(key, field));
        if self.ocr.hints.len() != before {
            cx.notify();
        }
    }

    /// 识别的整体说明（界面测试用）。
    pub(super) fn recognition_notes(&self) -> &[String] {
        &self.ocr.notes
    }

    /// 识别一张入职表的照片：在后台线程做，做完把结果填进表单。
    pub(super) fn recognize_form_photo(
        &mut self,
        bytes: Vec<u8>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ocr.running {
            return;
        }
        self.ocr.running = true;
        self.ocr.problem = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            // 模型放在后台线程跑，界面的线程不被占着；结果回来再动表单
            let recognized = cx
                .background_executor()
                .spawn(async move { hr_app::ocr::recognize(&bytes) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.ocr.running = false;
                match recognized {
                    Ok(recognized) => this.apply_recognition(&recognized, window, cx),
                    Err(error) => {
                        this.ocr.problem = Some(error.to_string());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// 识别做完了：结果填进对应的栏目，把握不够大的挂上提醒，整体说明留在这一块里。
    pub(super) fn apply_recognition(
        &mut self,
        recognized: &Recognition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut filled = 0usize;
        let mut unmatched = Vec::new();
        let mut writes = Vec::new();
        let mut hints = Vec::new();
        for found in &recognized.fields {
            let Some(key) = found.field.form_key() else {
                // 档案里没有的栏目（联系电话、学历……）不填；整体说明里会提到它们认出了什么
                continue;
            };
            let value = match self.pick_of(key) {
                // 下拉存的是编码：认出来的多半是名称，对上哪一项就填那一项的编码
                Some(pick) => match pick.code_for(&found.text) {
                    Some(code) => code,
                    None => {
                        unmatched.push(format!(
                            "{}认出是“{}”，下拉里没有对得上的选项，请手工选择。",
                            found.field.label(),
                            found.text
                        ));
                        continue;
                    }
                },
                None => found.text.clone(),
            };
            filled += 1;
            writes.push((key, value));
            if let Some(note) = &found.note {
                hints.push((key, note.clone()));
            }
        }
        for (key, value) in &writes {
            self.fill(key, value, window, cx);
        }
        let attention = !hints.is_empty() || !unmatched.is_empty();
        let mut notes = vec![if filled == 0 {
            "这张照片上没认出能填进表单的内容，请手工填写。".to_string()
        } else {
            format!("已按入职表填入 {filled} 项，请对照原件过目后再保存。")
        }];
        notes.extend(unmatched);
        notes.extend(recognized.notes.iter().cloned());
        // 一项都没填时第一句已经说明了，不再把整张表的栏目列一遍。工号留空会自动生成，
        // 没认出来不用提醒"请手工填写"
        let unfilled: Vec<&str> = recognized
            .missing
            .iter()
            .filter(|label| label.as_str() != Field::EmployeeNo.label())
            .map(String::as_str)
            .collect();
        if filled > 0 && !unfilled.is_empty() {
            notes.push(format!(
                "这些栏目没认出内容，请手工填写：{}。",
                unfilled.join("、")
            ));
        }
        self.ocr = FormRecognition {
            running: false,
            notes,
            attention,
            problem: None,
            hints,
        };
        cx.notify();
    }

    /// 选一张入职表的照片来识别。对话框是系统的"打开"；取消什么都不做。
    pub(super) fn pick_form_photo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ocr.running {
            return;
        }
        let receiver = cx.prompt_for_paths(crate::support::pick_files(false));
        cx.spawn_in(window, async move |this, cx| {
            // 取消选择、或者打不开选择框时什么都不做
            let Ok(Ok(Some(mut paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.pop() else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| match std::fs::read(&path) {
                Ok(bytes) => this.recognize_form_photo(bytes, window, cx),
                Err(error) => {
                    this.ocr.problem = Some(format!("照片没读出来：{error}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 剪贴板里的一张入职表照片（截图，或者复制过来的图片文件）拿来识别。
    pub(super) fn paste_form_photo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ocr.running {
            return;
        }
        match clipboard_image(cx) {
            Ok(bytes) => self.recognize_form_photo(bytes, window, cx),
            Err(message) => {
                self.ocr.problem = Some(message.to_string());
                cx.notify();
            }
        }
    }

    /// "识别入职表"这一块：两个按钮加一句说明；识别中、做完了、没做成，都显示在下面。
    pub(super) fn render_ocr(&self, cx: &Context<Self>) -> impl IntoElement {
        let running = self.ocr.running;
        let outcome = if running {
            Some(
                div()
                    .id("employee-ocr-running")
                    .test_support()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(Spinner::new().small())
                    .child("正在识别，大约要几秒钟…")
                    .into_any_element(),
            )
        } else if let Some(problem) = &self.ocr.problem {
            // 提示条自己不登记测试编号，外面套一层带编号的
            Some(
                div()
                    .id("employee-ocr-problem")
                    .test_support()
                    .child(Alert::error(
                        "employee-ocr-problem-alert",
                        format!("入职表没认出来：{problem}"),
                    ))
                    .into_any_element(),
            )
        } else if let Some(lead) = self.ocr.notes.first() {
            // 有要重点看的地方用橙色提醒，一切都清楚就用绿色：颜色跟着事情的轻重走。
            // 看完可以关掉：这段说明占着表单顶上的地方，关掉以后栏目往上走，好核对
            let variant = if self.ocr.attention {
                AlertVariant::Warning
            } else {
                AlertVariant::Success
            };
            let form = cx.entity();
            Some(
                div()
                    .id("employee-ocr-notes")
                    .test_support()
                    .v_flex()
                    .gap_2()
                    .child(
                        Alert::new("employee-ocr-result", lead.clone())
                            .with_variant(variant)
                            .on_close(move |_, _, cx| {
                                form.update(cx, |this, cx| this.dismiss_recognition_notes(cx))
                            }),
                    )
                    .children(
                        self.ocr
                            .notes
                            .iter()
                            .skip(1)
                            .map(|note| div().text_sm().child(note.clone())),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        // 不另起"识别入职表"的小标题：表单本来就比窗口高，这一块越矮越好，标题并在说明里
        div()
            .id("employee-ocr")
            .test_support()
            .v_flex()
            .gap_2()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        metrics::inline_button("employee-ocr-pick")
                            .label("选照片识别…")
                            .disabled(running)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.pick_form_photo(window, cx)
                            })),
                    )
                    .child(
                        metrics::inline_button("employee-ocr-paste")
                            .label("粘贴照片识别")
                            .disabled(running)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.paste_form_photo(window, cx)
                            })),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("识别入职表：员工手填的《入职信息表》拍张照片，认出来的内容填进下面的表单；填入后请对照原件核对。"),
                    ),
            )
            .children(outcome)
    }

    /// 看完了识别说明，把它关掉（各栏目下面的提醒不受影响）。
    fn dismiss_recognition_notes(&mut self, cx: &mut Context<Self>) {
        self.ocr.notes.clear();
        self.ocr.attention = false;
        cx.notify();
    }
}
