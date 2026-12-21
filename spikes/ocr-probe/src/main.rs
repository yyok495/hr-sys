//! 调试工具：HR_SYS 的入职表识别（`hr_app::ocr`）在样张上的完整流程。
//! 样张一律是编造的内容（电脑字体渲染，或带编造信息的测试夹具）。
//!
//! 用法：
//! - `ocr-probe <运行库 dll> <图片>...`：打印每一项的结果和耗时。
//! - `ocr-probe inspect <运行库 dll> <图片>...`：同上，再打印中间结果（转了几次、转正角度、每个文字块、
//!   身份证那一行的竖线和每格认出的数字），排查"为什么没认对"时用。
//!
//! 运行库直接用仓库里的那份（`assets/ocr/onnxruntime.dll`）；正式运行时是释放到本机再加载。

use std::path::Path;
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let detailed = args.get(1).map(String::as_str) == Some("inspect");
    let rest = if detailed { &args[2..] } else { &args[1..] };
    if rest.len() < 2 {
        panic!("用法：ocr-probe [inspect] <运行库 dll> <图片>...");
    }
    hr_app::ocr::load_runtime(Path::new(&rest[0])).expect("加载运行库");
    for image in &rest[1..] {
        let bytes = std::fs::read(image).expect("读图片");
        let start = Instant::now();
        match hr_app::ocr::inspect(&bytes) {
            Ok((result, inspection)) => {
                print_result(image, &result, start.elapsed());
                if detailed {
                    print_inspection(&inspection);
                }
            }
            Err(error) => println!("== {image}：失败（{:?}）：{error}", start.elapsed()),
        }
    }
}

fn print_result(image: &str, result: &hr_app::ocr::Recognition, elapsed: std::time::Duration) {
    println!("== {image}：{} 个标签，{elapsed:?}", result.labels_found);
    for field in &result.fields {
        println!(
            "  {:<10} {:<22} 把握 {:.2} {}",
            field.field.label(),
            field.text,
            field.confidence,
            field.note.as_deref().unwrap_or("")
        );
    }
    if !result.missing.is_empty() {
        println!("  没认出内容：{}", result.missing.join("、"));
    }
    for (label, text) in &result.unplaced {
        println!("  没有对应栏目：{label} {text}");
    }
    for note in &result.notes {
        println!("  · {note}");
    }
}

fn print_inspection(inspection: &hr_app::ocr::Inspection) {
    println!(
        "  [转了 {} 次 90°，按倾角转正 {:.2}°，{} 个文字块]",
        inspection.quarter_turns,
        inspection.deskew_degrees,
        inspection.blocks.len()
    );
    for (rect, text, score) in &inspection.blocks {
        println!(
            "    ({:>4},{:>4})-({:>4},{:>4}) {:.2} {:?}",
            rect.left, rect.top, rect.right, rect.bottom, score, text
        );
    }
    println!("  [身份证的竖线] {:?}", inspection.id_lines);
    for (name, cells) in [
        ("逐格只认数字", &inspection.id_cells),
        ("整页认出的数字按格归位", &inspection.id_cells_by_page),
    ] {
        let shown: Vec<String> = cells
            .iter()
            .map(|cell| match cell {
                Some((digit, score)) => format!("{digit}({score:.2})"),
                None => "_".to_string(),
            })
            .collect();
        println!("  [身份证：{name}] {}", shown.join(" "));
    }
}
