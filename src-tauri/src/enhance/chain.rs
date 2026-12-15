use super::SeqMap;
use crate::{
    config::PrfItem,
    utils::{dirs, help},
};
use clash_verge_logging::{Type, logging};
use parking_lot::Mutex;
use serde_yaml_ng::Mapping;
use smartstring::alias::String;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};
use std::time::SystemTime;
use tokio::fs;

#[derive(Debug)]
pub struct ChainItem {
    pub uid: String,
    pub data: ChainType,
}

#[derive(Debug)]
pub enum ChainType {
    Merge(Mapping),
    Script(String),
    Rules(SeqMap),
    Proxies(SeqMap),
    Groups(SeqMap),
}

struct CachedChain {
    mtime: SystemTime,
    len: u64,
    item: Arc<ChainItem>,
}

static CHAIN_CACHE: LazyLock<Mutex<HashMap<PathBuf, CachedChain>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

// Helper trait to allow async conversion
pub trait AsyncChainItemFrom {
    async fn from_async(item: &PrfItem) -> Option<Arc<ChainItem>>;
}

impl AsyncChainItemFrom for Option<Arc<ChainItem>> {
    async fn from_async(item: &PrfItem) -> Self {
        let itype = item.itype.as_ref()?.as_str();
        let file = item.file.clone()?;
        let uid = item.uid.clone().unwrap_or_else(|| "".into());
        let path = dirs::app_profiles_dir().ok()?.join(file.as_str());

        let meta = fs::metadata(&path).await.ok()?;
        let (mtime, len) = (meta.modified().ok()?, meta.len());
        if let Some(cached) = CHAIN_CACHE.lock().get(&path)
            && cached.mtime == mtime
            && cached.len == len
        {
            return Some(Arc::clone(&cached.item));
        }

        // 读取/解析失败必须可见：静默返回 None 会让 enhance 用空默认值继续，
        // 用户的 rules/proxies/groups 增量无声丢失（merge 路径在 read_mapping
        // 内已有日志，其余类型在这里补齐）。
        let log_skip = |itype: &str, err: &dyn std::fmt::Display| {
            logging!(
                error,
                Type::Config,
                "enhance chain: failed to load {itype} item \"{uid}\" ({}): {err}",
                path.display()
            );
        };

        let loaded = Arc::new(match itype {
            "script" => {
                let script = match fs::read_to_string(&path).await {
                    Ok(content) => content.into(),
                    Err(err) => {
                        log_skip(itype, &err);
                        return None;
                    }
                };
                Some(ChainItem {
                    uid: uid.clone(),
                    data: ChainType::Script(script),
                })
            }
            "merge" => {
                let mapping = match help::read_mapping(&path).await {
                    Ok(mapping) => mapping,
                    Err(err) => {
                        log_skip(itype, &err);
                        return None;
                    }
                };
                Some(ChainItem {
                    uid: uid.clone(),
                    data: ChainType::Merge(mapping),
                })
            }
            "rules" | "proxies" | "groups" => {
                let seq_map = match help::read_yaml::<SeqMap>(&path).await {
                    Ok(seq_map) => seq_map,
                    Err(err) => {
                        log_skip(itype, &err);
                        return None;
                    }
                };
                let data = match itype {
                    "rules" => ChainType::Rules(seq_map),
                    "proxies" => ChainType::Proxies(seq_map),
                    _ => ChainType::Groups(seq_map),
                };
                Some(ChainItem { uid: uid.clone(), data })
            }
            _ => None,
        }?);

        CHAIN_CACHE.lock().insert(
            path,
            CachedChain {
                mtime,
                len,
                item: Arc::clone(&loaded),
            },
        );
        Some(loaded)
    }
}
