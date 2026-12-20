//! 模块注册表：管理器从这里取得全部模块。
//!
//! 注册顺序即管理器导航顺序；新增模块只需在此追加一行，
//! 不需要改动管理器窗口代码。

use crate::core::module::Module;

use super::article::ArticleModule;
use super::class_tools::ClassToolsModule;
use super::countdown::CountdownModule;
use super::news::NewsModule;

/// 创建全部模块（顺序即导航顺序）。
pub fn create_modules() -> Vec<Box<dyn Module>> {
    vec![
        Box::new(CountdownModule::default()),
        Box::new(ArticleModule::default()),
        Box::new(NewsModule::default()),
        Box::new(ClassToolsModule::default()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_lists_modules_in_order() {
        let modules = create_modules();
        let ids: Vec<&str> = modules.iter().map(|module| module.id()).collect();
        assert_eq!(ids, ["countdown", "article", "news", "class_tools"]);
        assert!(modules.iter().all(|module| !module.name().is_empty()));
        assert!(modules.iter().any(|module| module.has_window()));
    }
}
