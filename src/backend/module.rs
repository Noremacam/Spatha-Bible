use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModuleType {
    Bible,
    Commentary,
    LexiconDict,
    GenBook,
    DailyDevotional,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModuleInfo {
    pub name: String,
    pub description: String,
    pub module_type: ModuleType,
    pub language: String,
    pub version: String,
    #[serde(default)]
    pub is_encrypted: bool,
    pub is_locked: bool,
    #[serde(default)]
    pub unlock_info: Option<String>,
    pub about: Option<String>,
}

impl ModuleInfo {
    pub fn new(name: &str, description: &str, module_type: ModuleType, language: &str) -> Self {
        Self {
            name: name.to_string(),
            description: description.to_string(),
            module_type,
            language: language.to_string(),
            version: "1.0".to_string(),
            is_encrypted: false,
            is_locked: false,
            unlock_info: None,
            about: None,
        }
    }
}
