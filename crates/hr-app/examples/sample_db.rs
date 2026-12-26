//! 编造示例数据的工具。示例内容全部是编造的（见 `hr_app::sample`），给真实窗口截图、演示版、测试准备数据用。
//!
//! ```text
//! 新建：cargo run -p hr-app --example sample_db -- <数据目录>
//! 补缺：cargo run -p hr-app --example sample_db -- <数据目录> --top-up
//! ```
//!
//! 新建要求目录里还没有库，已经有库时什么都不做（不覆盖已有的数据）。
//! 补缺给已有的库加示例数据里还没有的人：先把现在的数据备份一份（备份目录里 `before-import-` 开头），
//! 库里已有的工号（包括已作废的）一律不动，所以使用者自己登记的人、加的照片、改过的设置、
//! 登记过的参保和基数、存过的社保参数版本都不受影响；示例要用的退休参数只在还没设置时填上。
//! 补的时候程序要关着。补缺要建演示月份时先启用社保自动计算再建（S10）；库里已有更晚的
//! 工资月份、演示月份没有补时不启用，输出里写明。

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().unwrap_or_else(|| {
        panic!("用法：cargo run -p hr-app --example sample_db -- <数据目录> [--top-up]")
    });
    let only_missing = args.next().as_deref() == Some("--top-up");
    let database = std::path::Path::new(&dir).join("hr_data.db");

    if only_missing {
        let (service, _) = hr_app::HrService::open(&dir, "示例数据")
            .unwrap_or_else(|error| panic!("打开数据文件：{error}"));
        let (result, backup) = service
            .top_up_sample()
            .unwrap_or_else(|error| panic!("补示例数据：{error}"));
        println!("备份：{}", backup.display());
        println!(
            "补了 {} 人：{}",
            result.added.len(),
            result.added.join("、")
        );
        println!("填了参数：{}", result.filled_parameters.join("、"));
        if result.payroll.is_empty() {
            // 跳过工资示例时原因在结果里（编辑中和已封账的演示月份都在，或者库里已经有别的工资月份）
            if let Some(reason) = result.payroll_skipped {
                println!("工资示例：{reason}");
            } else {
                println!("工资示例：没有要补的");
            }
        } else {
            println!("补了工资示例：{}", result.payroll.join("、"));
        }
        // 社保（S10）：补出了演示月份就先启用了自动计算（先启用再建月份）；
        // 库里已经有工资月份时不启用，话里带着去路
        if result.social_auto_enabled {
            println!("已启用社保公积金自动计算：K / M / O / 大病 / P 五项改为按基数和比例计算");
        } else if let Some(note) = result.social_note {
            println!("社保：{note}");
        }
        return;
    }

    if database.exists() {
        println!("{} 里已经有库，没有动它", dir);
        return;
    }
    let (_, _) = hr_app::HrService::with_sample(&dir, "示例数据")
        .unwrap_or_else(|error| panic!("建示例库：{error}"));
    println!("已生成 {}", database.display());
}
