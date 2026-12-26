//! 历史对账工具（WP40）的命令行入口。对账的流程、认人和报告都在 `reconcile/` 子模块里，
//! 这里只解析命令行、报错退出：真实的对账由使用者拿脱敏副本在仓库外执行，结果不进代码库（红线 1）。
//!
//! ```text
//! cargo run -p hr-app --example reconcile -- <输出目录> <工资表.xlsx>=<工资月份 YYYY-MM>[:<税款所属期 YYYY-MM>] … \
//!     [--deductions <扣除与期初数的表>] [--name-map <姓名–工号对照表>] [--agent-tax <扣缴申报表>]
//! ```

use std::process::ExitCode;

mod args;
mod engine;
mod history;
mod report;

use args::{parse_args, usage};

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("{}", usage());
        return ExitCode::SUCCESS;
    }
    let input = match parse_args(&argv) {
        Ok(input) => input,
        Err(text) => {
            eprintln!("{text}");
            eprintln!("{}", usage());
            return ExitCode::FAILURE;
        }
    };
    match engine::run(&input) {
        Ok(summary) => {
            // 引擎已经打印过各月汇总，这里只补两句：认人方式（各月报告首页也有）和临时库在哪——
            // 临时库是派生数据，对完可以整个删掉
            println!(
                "认人方式：{}；给了 {} 个可选输入、缺 {} 项（明细见各月报告首页）",
                if summary.by_name_recognized {
                    "按姓名"
                } else {
                    "按对照表的工号"
                },
                summary.given_inputs.len(),
                summary.missing_inputs.len(),
            );
            println!(
                "共对 {} 个月，临时库在 {}（对完可以删掉）",
                summary.months.len(),
                summary.db_dir.display()
            );
            ExitCode::SUCCESS
        }
        Err(text) => {
            eprintln!("对账没有跑完：{text}");
            ExitCode::FAILURE
        }
    }
}
