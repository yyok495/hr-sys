//! 生成导入测试用的编造文件：`cargo run -p hr-app --example fixture -- <输出的 .xlsx 文件>`。
//!
//! 文件内容和集成测试里用的是同一份编造数据（`hr_app::sample::write_roster_workbook`）。
//! 需要重新生成 `.xls` 夹具时，先用它写出 `.xlsx`，再用 Excel 另存为 `.xls`（Excel 97-2003 工作簿），
//! 放到 `tests/fixtures/`。文件里全是编造的数据，可以放进仓库。
//!
//! 再给第二个参数时，改为列出那个工作簿里的工作表（看 `.xls` 夹具用）：
//! `cargo run -p hr-app --example fixture -- --list <某个 .xls 或 .xlsx 文件>`。

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [flag, file] if flag == "--list" => {
            let scanned = hr_app::HrService::scan_workbook(std::path::Path::new(file))
                .unwrap_or_else(|err| panic!("读不了 {file}：{err}"));
            for sheet in &scanned.sheets {
                println!(
                    "{} | {:?} | {} 行 | {}",
                    sheet.name, sheet.suggested, sheet.row_count, sheet.title
                );
            }
        }
        [output] => {
            let file = hr_app::sample::write_roster_workbook(std::path::Path::new(output), false);
            println!("已生成 {}", file.display());
        }
        _ => panic!("用法：cargo run -p hr-app --example fixture -- <输出的 .xlsx 文件>"),
    }
}
