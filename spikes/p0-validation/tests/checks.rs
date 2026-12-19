//! 不依赖界面的自检项回归：`cargo test -p p0-validation`。

mod common;

use common::temp_out_dir;

#[test]
fn headless_checks_all_pass() {
    let dir = temp_out_dir("checks");
    let results = p0_validation::checks::run_all(&dir);
    let mut failures = String::new();
    for result in &results {
        if !result.ok {
            failures.push_str(&format!("[失败] {}: {}\n", result.name, result.detail));
        }
    }
    let _unused = std::fs::remove_dir_all(&dir);
    assert!(failures.is_empty(), "存在未通过的自检项：\n{failures}");
}

#[test]
fn form_row_round_trip_keeps_cents_exact() {
    let dir = temp_out_dir("form");
    let row = p0_validation::checks::FormRow {
        emp_no: "E00042".to_string(),
        name: "测试员工".to_string(),
        base_pay_cents: 1_234_567,
        dept: "财务部".to_string(),
        hire_date: "2026-03-16".to_string(),
    };
    p0_validation::checks::upsert_form_row(&dir, &row).expect("写入表单记录失败");
    let found = p0_validation::checks::find_form_row(&dir, "E00042").expect("查询失败");
    let _unused = std::fs::remove_dir_all(&dir);
    assert_eq!(found, Some(row));
}
