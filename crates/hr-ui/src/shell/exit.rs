//! 退出程序前的备份询问（使用者 2026-12-19 的要求：备份改成退出时先问、同意了再做）。
//!
//! 点标题栏的 ×、按 Alt+F4、从任务栏关闭，都先弹出一个对话框：备份并退出 / 直接退出 / 取消。
//! 对话框里写明上次备份是什么时候，由使用者决定这一次要不要备。备份在后台线程做，做完才真正
//! 关窗口；没做成时留在程序里说明原因，仍由使用者决定要不要不备份直接退出。
//!
//! 每次退出都问，不猜"这次没改数据"：数据改没改只有备份能兜底，多问一句比漏一次备份划算。

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::WindowExt;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::{App, Context, ParentElement, SharedString, Window, px};

use super::AppShell;

/// 退出询问里三个按钮的元素编号：取消、直接退出、备份并退出。
const CANCEL_ID: &str = "exit-cancel";
const LEAVE_ID: &str = "exit-leave";
const BACKUP_ID: &str = "exit-backup";
/// 两个对话框的宽度，和"二次确认"对话框一样。
const DIALOG_WIDTH: gpui_kit::Pixels = px(520.);

impl AppShell {
    /// 弹出退出的询问。已经在问、或者正在备份时不重复弹。
    pub fn ask_before_exit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.exit_prompt || self.exiting {
            return;
        }
        self.exit_prompt = true;
        let shell = cx.entity();
        let last = self
            .last_backup
            .clone()
            .unwrap_or_else(|| "还没有做过备份。".to_string());
        let directory = self
            .service
            .backup_directory()
            .map(|dir| dir.display().to_string())
            .unwrap_or_default();
        let where_to = if directory.is_empty() {
            "备份会存到备份目录。".to_string()
        } else {
            format!("备份会存到：{directory}")
        };
        let description: SharedString = format!("上次备份：{last}\n{where_to}").into();
        window.open_alert_dialog(cx, move |alert, _, _| {
            // 这个建造函数可能被调用多次（对话框那一层重建时），所以每次进来各克隆一份
            let cancel_shell = shell.clone();
            let leave_shell = shell.clone();
            let backup_shell = shell.clone();
            let close_shell = shell.clone();
            alert
                .title("退出前要备份数据吗？")
                .description(description.clone())
                .width(DIALOG_WIDTH)
                .footer(
                    DialogFooter::new()
                        .child(Button::new(CANCEL_ID).label("取消").on_click(
                            move |_, window, cx| {
                                window.close_dialog(cx);
                                cancel_shell
                                    .update(cx, |shell, cx| shell.exit_prompt_cancelled(cx));
                            },
                        ))
                        .child(Button::new(LEAVE_ID).label("直接退出").on_click(
                            move |_, window, cx| schedule_leave(&leave_shell, window, cx),
                        ))
                        .child(
                            Button::new(BACKUP_ID)
                                .primary()
                                .label("备份并退出")
                                .on_click(move |_, window, cx| {
                                    // 备份要花一点时间：先把询问关掉，备份在后台做，做完再关窗口
                                    window.close_dialog(cx);
                                    backup_shell.update(cx, |shell, cx| {
                                        shell.backup_then_leave(window, cx)
                                    });
                                }),
                        ),
                )
                // 按 Esc 关掉询问：记下"没有在问了"，下次关窗口还会再问
                .on_close(move |_, _, cx| {
                    close_shell.update(cx, |shell, cx| shell.exit_prompt_cancelled(cx));
                })
        });
    }

    /// 退出的询问被取消了（点了取消或按 Esc）：留在程序里，下次关窗口还会再问。
    fn exit_prompt_cancelled(&mut self, cx: &mut Context<Self>) {
        self.exit_prompt = false;
        cx.notify();
    }

    /// 在后台做退出时的备份，做完关窗口；没做成就说明原因，仍然可以不备份直接退出。
    fn backup_then_leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.exit_prompt = false;
        self.exiting = true;
        cx.notify();
        let service = Arc::clone(&self.service);
        cx.spawn_in(window, async move |this, cx| {
            // 备份放到后台线程做，数据大的时候不卡界面
            let result = cx
                .background_executor()
                .spawn(async move { service.backup_on_exit() })
                .await;
            let _ = this.update_in(cx, move |shell, window, cx| {
                shell.backup_then_leave_done(result, window, cx)
            });
        })
        .detach();
    }

    fn backup_then_leave_done(
        &mut self,
        result: Result<PathBuf, hr_app::AppError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.exiting = false;
        match result {
            Ok(_) => self.leave(window, cx),
            Err(error) => {
                cx.notify();
                self.ask_leave_without_backup(error.to_string(), window, cx);
            }
        }
    }

    /// 备份没做成：留在程序里说明原因，由使用者决定要不要不备份直接退出。
    fn ask_leave_without_backup(
        &mut self,
        error: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shell = cx.entity();
        let description: SharedString = format!(
            "{error}\n可以点「取消」留在程序里，到「备份与恢复」页看看备份目录能不能用；\
             也可以「直接退出」，这一次不备份。"
        )
        .into();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let ok_shell = shell.clone();
            alert
                .title("备份没有做成")
                .description(description.clone())
                .width(DIALOG_WIDTH)
                .confirm()
                .ok_text("直接退出")
                .cancel_text("取消")
                .on_ok(move |_, window, cx| {
                    schedule_leave(&ok_shell, window, cx);
                    true
                })
        });
    }

    /// 真正关窗口。不经"关窗口之前"的询问，所以不会再弹一次。
    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.exit_prompt = false;
        window.close_dialog(cx);
        cx.notify();
        window.remove_window();
    }

    /// 退出询问是不是正开着（界面测试用）。
    pub fn exit_prompt_shown(&self) -> bool {
        self.exit_prompt
    }

    /// 退出时的备份是不是正在做（界面测试用）。
    pub fn exiting(&self) -> bool {
        self.exiting
    }
}

/// 关窗口要等这一次点击处理完再做：对话框自己的收尾还在进行，现在就拆窗口会出乱子。
fn schedule_leave(shell: &gpui_kit::Entity<AppShell>, window: &mut Window, cx: &mut App) {
    shell.update(cx, |_, cx| {
        cx.defer_in(window, |shell, window, cx| shell.leave(window, cx))
    });
}
