//! 二期"工资"组的四个页面：工资表、薪酬标准、个税资料、工资规则（含工资项目维护）。
//!
//! 页面实体都是 `pub struct`，构造签名同一期：`(service, hub, window, cx)`；数据从
//! `hr_app::pay::view` 的展示结构取。页面之间不互相引用：跳转经
//! [`crate::support::Navigator`] 交给外壳，数据变了碰 [`crate::support::DataHub`]
//! 让各页面自己重新取数。
//!
//! 模块登记在 WP20 一次建齐（`payroll` / `standards` / `rules` 的子模块声明在各自
//! 的页面文件里），后面的界面工作包只填自己那个文件，不再改本文件。

pub mod adjustment;
pub mod items;
pub mod payroll;
pub mod rules;
pub mod standards;
pub mod standards_import;
pub mod tax_check;
pub mod tax_data;
pub mod tax_table;
