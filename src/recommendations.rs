use crate::config::{AppConfig, RecommendationSourceMode, RingSlot, SlotAction};
use crate::launcher::{
    expand_env_vars, extract_file_name_lower, normalize_path_key, resolve_match_target,
};
use crate::stacky::{
    decay_score, is_recommendable_slot, local_time_hm, resolve_stacky_usage_stats_path,
    time_slot_index, GLOBAL_WEIGHT, HALF_LIFE_SECS, RECOMMEND_MIN_SCORE, SLOT_HALF_LIFE_SECS,
    SLOT_WEIGHT,
};
use crate::win32::windows::{window_matches_target, WindowInfo};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use tempfile::NamedTempFile;

const TIME_BUCKET_COUNT: usize = 4;

/// 兼容 Stacky `.usage_stats.json` 格式的单应用使用统计记录。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UsageStatEntry {
    #[serde(default)]
    pub score: Option<f64>,
    #[serde(default)]
    pub count: Option<f64>,
    #[serde(default)]
    pub slots: Vec<f64>,
    #[serde(default)]
    pub last: Option<f64>,
    #[serde(default)]
    pub dismissed: bool,
}

/// 返回与 `config.json` 同级目录的本地推荐统计文件路径 `usage_stats.json`。
pub fn resolve_local_usage_stats_path(config_path: &Path) -> PathBuf {
    config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.join("usage_stats.json"))
        .unwrap_or_else(|| PathBuf::from("usage_stats.json"))
}

fn sanitize_non_neg_finite(value: Option<f64>) -> f64 {
    value
        .filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or(0.0)
}

fn merge_usage_entries(a: UsageStatEntry, b: UsageStatEntry) -> UsageStatEntry {
    let dismissed = a.dismissed || b.dismissed;
    let a_last = a.last.filter(|v| v.is_finite());
    let b_last = b.last.filter(|v| v.is_finite());
    let ref_last = match (a_last, b_last) {
        (Some(x), Some(y)) => Some(x.max(y)),
        (Some(x), None) => Some(x),
        (None, Some(y)) => Some(y),
        (None, None) => None,
    };

    let age_for = |last: Option<f64>| match (ref_last, last) {
        (Some(r), Some(l)) => (r - l).max(0.0),
        _ => 0.0,
    };
    let age_a = age_for(a_last);
    let age_b = age_for(b_last);

    let g_a_opt = a.score.or(a.count).filter(|v| v.is_finite() && *v >= 0.0);
    let g_b_opt = b.score.or(b.count).filter(|v| v.is_finite() && *v >= 0.0);
    let score = match (g_a_opt, g_b_opt) {
        (None, None) => None,
        (ga, gb) => {
            let va = ga.map_or(0.0, |v| decay_score(v, age_a, HALF_LIFE_SECS));
            let vb = gb.map_or(0.0, |v| decay_score(v, age_b, HALF_LIFE_SECS));
            Some(va + vb)
        }
    };

    let c_a_opt = a.count.filter(|v| v.is_finite() && *v >= 0.0);
    let c_b_opt = b.count.filter(|v| v.is_finite() && *v >= 0.0);
    let count = match (c_a_opt, c_b_opt) {
        (None, None) => None,
        (ca, cb) => Some(ca.unwrap_or(0.0) + cb.unwrap_or(0.0)),
    };

    let slots = if a.slots.is_empty() && b.slots.is_empty() {
        Vec::new()
    } else {
        (0..TIME_BUCKET_COUNT)
            .map(|i| {
                let sa = sanitize_non_neg_finite(a.slots.get(i).copied());
                let sb = sanitize_non_neg_finite(b.slots.get(i).copied());
                decay_score(sa, age_a, SLOT_HALF_LIFE_SECS)
                    + decay_score(sb, age_b, SLOT_HALF_LIFE_SECS)
            })
            .collect()
    };

    UsageStatEntry {
        score,
        count,
        slots,
        last: ref_last,
        dismissed,
    }
}

fn parse_usage_entry_lenient(val: &serde_json::Value) -> Option<UsageStatEntry> {
    let obj = val.as_object()?;
    let read_opt_num = |key: &str| -> Option<f64> {
        obj.get(key)
            .and_then(|v| v.as_f64())
            .filter(|v| v.is_finite() && *v >= 0.0)
    };
    let slots = obj
        .get("slots")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .take(TIME_BUCKET_COUNT)
                .map(|x| sanitize_non_neg_finite(x.as_f64()))
                .collect()
        })
        .unwrap_or_default();
    let last = obj
        .get("last")
        .and_then(|v| v.as_f64())
        .filter(|v| v.is_finite());
    let dismissed = obj
        .get("dismissed")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    Some(UsageStatEntry {
        score: read_opt_num("score"),
        count: read_opt_num("count"),
        slots,
        last,
        dismissed,
    })
}

fn parse_normalized_usage_map(raw_json: &str) -> HashMap<String, UsageStatEntry> {
    // 剥离 Windows 编辑器可能写入的 UTF-8 BOM，并逐条容错解析避免单条损坏连坐整表
    let stripped = raw_json.strip_prefix('\u{feff}').unwrap_or(raw_json);
    let Ok(serde_json::Value::Object(raw_obj)) = serde_json::from_str::<serde_json::Value>(stripped)
    else {
        return HashMap::new();
    };
    let mut norm_map: HashMap<String, UsageStatEntry> = HashMap::with_capacity(raw_obj.len());
    for (k, raw_v) in raw_obj {
        let key = normalize_path_key(&expand_env_vars(&k));
        if key.is_empty() {
            continue;
        }
        let Some(entry) = parse_usage_entry_lenient(&raw_v) else {
            continue;
        };
        if let Some(existing) = norm_map.remove(&key) {
            norm_map.insert(key, merge_usage_entries(existing, entry));
        } else {
            norm_map.insert(key, entry);
        }
    }
    norm_map
}

fn load_usage_map(path: &Path) -> HashMap<String, UsageStatEntry> {
    let Ok(raw) = fs::read_to_string(path) else {
        return HashMap::new();
    };
    parse_normalized_usage_map(&raw)
}

fn save_usage_map_atomic(path: &Path, map: &HashMap<String, UsageStatEntry>) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .map_err(|e| format!("创建推荐统计目录失败 {}: {e}", parent.display()))?;
    // 使用有序 BTreeMap 序列化，保证落盘 JSON 键顺序确定且可复现
    let ordered: BTreeMap<&String, &UsageStatEntry> = map.iter().collect();
    let bytes = serde_json::to_vec_pretty(&ordered)
        .map_err(|e| format!("序列化推荐统计失败: {e}"))?;
    let mut tmp = NamedTempFile::new_in(parent)
        .map_err(|e| format!("创建推荐统计临时文件失败: {e}"))?;
    tmp.write_all(&bytes)
        .and_then(|_| tmp.flush())
        .and_then(|_| tmp.as_file().sync_all())
        .map_err(|e| format!("写入推荐统计临时文件失败: {e}"))?;
    tmp.persist(path)
        .map_err(|e| format!("原子落盘推荐统计失败: {}", e.error))?;
    Ok(())
}

/// 按半衰期衰减规则为目标应用累加一次使用记录，保留原有 `dismissed` 状态。
pub fn apply_usage_increment(
    map: &mut HashMap<String, UsageStatEntry>,
    target_path: &str,
    now_unix_secs: f64,
    local_hour: u16,
) {
    let key = normalize_path_key(&expand_env_vars(target_path));
    if key.is_empty() {
        return;
    }
    let entry = map.entry(key).or_default();
    if entry.slots.len() < TIME_BUCKET_COUNT {
        entry.slots.resize(TIME_BUCKET_COUNT, 0.0);
    }

    let safe_now = if now_unix_secs.is_finite() {
        now_unix_secs
    } else {
        0.0
    };
    let last = entry.last.filter(|v| v.is_finite()).unwrap_or(safe_now);
    let age = (safe_now - last).max(0.0);

    let prev_global = sanitize_non_neg_finite(entry.score.or(entry.count));
    let g = decay_score(prev_global, age, HALF_LIFE_SECS) + 1.0;

    for bucket in entry.slots.iter_mut().take(TIME_BUCKET_COUNT) {
        let prev_bucket = sanitize_non_neg_finite(Some(*bucket));
        *bucket = decay_score(prev_bucket, age, SLOT_HALF_LIFE_SECS);
    }
    let cur_slot = time_slot_index(local_hour);
    entry.slots[cur_slot] += 1.0;

    entry.score = Some(g);
    entry.count = Some(sanitize_non_neg_finite(entry.count) + 1.0);
    entry.last = Some(safe_now);
}

fn current_unix_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// 记录一次应用启动或窗口激活；写盘失败时静默忽略，不打断启动流程。
pub fn record_app_usage(stats_path: &Path, target_path: &str) {
    let key = normalize_path_key(&expand_env_vars(target_path));
    if key.is_empty() {
        return;
    }
    let mut map = load_usage_map(stats_path);
    let now_secs = current_unix_secs();
    let (hour, _) = local_time_hm();
    apply_usage_increment(&mut map, &key, now_secs, hour);
    let _ = save_usage_map_atomic(stats_path, &map);
}

/// 将指定应用标记为「不再推荐此应用」，写入 OneRing 本地统计文件（绝不触碰外部 Stacky 文件）。
pub fn dismiss_recommendation(stats_path: &Path, target_path: &str) -> Result<(), String> {
    let key = normalize_path_key(&expand_env_vars(target_path));
    if key.is_empty() {
        return Err("推荐目标路径为空".to_string());
    }
    let mut map = load_usage_map(stats_path);
    map.entry(key).or_default().dismissed = true;
    save_usage_map_atomic(stats_path, &map)
}

/// 删除 OneRing 本地推荐统计文件；存在并删除返回 `Ok(true)`，原本不存在返回 `Ok(false)`。
pub fn reset_local_usage_stats(stats_path: &Path) -> Result<bool, String> {
    if !stats_path.exists() {
        return Ok(false);
    }
    match fs::remove_file(stats_path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("删除本地推荐统计失败 {}: {e}", stats_path.display())),
    }
}

fn score_entry(entry: &UsageStatEntry, now_unix_secs: f64, cur_slot: usize) -> f64 {
    let safe_now = if now_unix_secs.is_finite() {
        now_unix_secs
    } else {
        0.0
    };
    let raw_global = sanitize_non_neg_finite(entry.score.or(entry.count));
    let last = entry.last.filter(|v| v.is_finite()).unwrap_or(safe_now);
    let age = (safe_now - last).max(0.0);
    let g = decay_score(raw_global, age, HALF_LIFE_SECS);
    let s_raw = sanitize_non_neg_finite(entry.slots.get(cur_slot).copied());
    let s = decay_score(s_raw, age, SLOT_HALF_LIFE_SECS);
    GLOBAL_WEIGHT * g + SLOT_WEIGHT * s
}

fn build_rec_slot(cand: &RingSlot) -> RingSlot {
    let mut rec_slot = cand.clone();
    rec_slot.id = format!("hub-rec:{}", cand.id);
    rec_slot.children.clear();
    rec_slot
}

/// 纯函数：按指定数据源模式（自动融合 / 仅 OneRing / 仅 Stacky）计算「此刻建议」Top N，
/// 并在尚无历史记录时按当前运行窗口提供冷启动兜底。
#[allow(clippy::too_many_arguments)]
pub fn compute_recommendations_with_source(
    source: RecommendationSourceMode,
    local_json: Option<&str>,
    stacky_json: Option<&str>,
    slots: &[RingSlot],
    running_windows: &[WindowInfo],
    now_unix_secs: f64,
    local_hour: u16,
    limit: usize,
) -> Vec<RingSlot> {
    if limit == 0 || slots.is_empty() {
        return Vec::new();
    }

    let local_stats = local_json
        .map(parse_normalized_usage_map)
        .unwrap_or_default();
    let stacky_stats = if source == RecommendationSourceMode::LocalOnly {
        HashMap::new()
    } else {
        stacky_json
            .map(parse_normalized_usage_map)
            .unwrap_or_default()
    };

    let cur_slot = time_slot_index(local_hour);
    let mut scored: Vec<(f64, RingSlot)> = Vec::new();
    let mut cold_candidates: Vec<&RingSlot> = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();

    for cand in slots
        .iter()
        .filter(|root| root.enabled)
        .flat_map(|root| {
            std::iter::once(root).chain(root.children.iter().filter(|child| child.enabled))
        })
    {
        if !is_recommendable_slot(cand) {
            continue;
        }
        let target = match &cand.action {
            SlotAction::LaunchApp { target, .. } => target.as_str(),
            _ => continue,
        };
        let key = normalize_path_key(&expand_env_vars(target));
        if key.is_empty() || !seen_paths.insert(key.clone()) {
            continue;
        }

        let local_entry = local_stats.get(&key);
        let stacky_entry = stacky_stats.get(&key);
        let is_dismissed = match source {
            RecommendationSourceMode::LocalOnly => local_entry.is_some_and(|e| e.dismissed),
            RecommendationSourceMode::Auto | RecommendationSourceMode::StackyOnly => {
                local_entry.is_some_and(|e| e.dismissed)
                    || stacky_entry.is_some_and(|e| e.dismissed)
            }
        };
        if is_dismissed {
            continue;
        }

        cold_candidates.push(cand);

        let local_score = if source == RecommendationSourceMode::StackyOnly {
            0.0
        } else {
            local_entry
                .map(|e| score_entry(e, now_unix_secs, cur_slot))
                .unwrap_or(0.0)
        };
        let stacky_score = if source == RecommendationSourceMode::LocalOnly {
            0.0
        } else {
            stacky_entry
                .map(|e| score_entry(e, now_unix_secs, cur_slot))
                .unwrap_or(0.0)
        };
        let total_score = local_score + stacky_score;
        if total_score >= RECOMMEND_MIN_SCORE {
            scored.push((total_score, build_rec_slot(cand)));
        }
    }

    if !scored.is_empty() {
        scored.sort_by(|a, b| b.0.total_cmp(&a.0));
        return scored.into_iter().take(limit).map(|(_, s)| s).collect();
    }

    if running_windows.is_empty() {
        return Vec::new();
    }

    // 冷启动兜底：仅在历史榜为空时，按前台 > 未最小化 > 最小化 + 原槽位顺序推荐运行中应用
    let mut cold_ranked: Vec<(u8, RingSlot)> = Vec::new();
    for cand in cold_candidates {
        let (target, match_exe) = match &cand.action {
            SlotAction::LaunchApp {
                target, match_exe, ..
            } => (target.as_str(), match_exe.as_deref()),
            _ => continue,
        };
        let primary_resolved = resolve_match_target(target, None);
        let p_norm = normalize_path_key(&primary_resolved);
        let p_name = extract_file_name_lower(&primary_resolved);

        let extra_resolved = match_exe
            .filter(|m| !m.trim().is_empty())
            .map(|m| resolve_match_target(target, Some(m)));
        let extra_norm = extra_resolved.as_deref().map(normalize_path_key);
        let extra_name = extra_resolved.as_deref().and_then(extract_file_name_lower);

        let mut best_rank: Option<u8> = None;
        for w in running_windows {
            let w_norm = normalize_path_key(&w.exe_path);
            let w_name = w.exe_name.to_lowercase();
            let matched = window_matches_target(
                &p_norm,
                p_name.as_deref(),
                &w_norm,
                &w_name,
                &w.title,
            ) || extra_norm.as_deref().is_some_and(|e_norm| {
                window_matches_target(e_norm, extra_name.as_deref(), &w_norm, &w_name, &w.title)
            });
            if matched {
                let rank = if w.is_foreground {
                    2
                } else if !w.is_minimized {
                    1
                } else {
                    0
                };
                best_rank = Some(best_rank.map_or(rank, |cur| cur.max(rank)));
            }
        }
        if let Some(rank) = best_rank {
            cold_ranked.push((rank, build_rec_slot(cand)));
        }
    }

    cold_ranked.sort_by(|a, b| b.0.cmp(&a.0));
    cold_ranked
        .into_iter()
        .take(limit)
        .map(|(_, s)| s)
        .collect()
}

/// 纯函数：融合 OneRing 本地统计与可选 Stacky 统计计算「此刻建议」Top N（`Auto` 模式快捷入口）。
#[cfg(test)]
pub fn compute_fused_recommendations(
    local_json: Option<&str>,
    stacky_json: Option<&str>,
    slots: &[RingSlot],
    running_windows: &[WindowInfo],
    now_unix_secs: f64,
    local_hour: u16,
    limit: usize,
) -> Vec<RingSlot> {
    compute_recommendations_with_source(
        RecommendationSourceMode::Auto,
        local_json,
        stacky_json,
        slots,
        running_windows,
        now_unix_secs,
        local_hour,
        limit,
    )
}

/// 严格只读读取本地 `usage_stats.json` 与可选 Stacky `.usage_stats.json` 并按数据源模式计算「此刻建议」。
pub fn load_recommendations(
    config_path: &Path,
    cfg: &AppConfig,
    slots: &[RingSlot],
    running_windows: &[WindowInfo],
    limit: usize,
) -> Vec<RingSlot> {
    if !cfg.recommendation.enabled {
        return Vec::new();
    }
    let source = cfg.recommendation.source;
    let local_path = resolve_local_usage_stats_path(config_path);
    let local_raw = fs::read_to_string(&local_path).ok();
    let stacky_raw = if source == RecommendationSourceMode::LocalOnly {
        None
    } else {
        let stacky_path = resolve_stacky_usage_stats_path(&cfg.stacky);
        fs::read_to_string(&stacky_path).ok()
    };
    let now_secs = current_unix_secs();
    let (hour, _) = local_time_hm();
    compute_recommendations_with_source(
        source,
        local_raw.as_deref(),
        stacky_raw.as_deref(),
        slots,
        running_windows,
        now_secs,
        hour,
        limit,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn mk_slot(id: &str, label: &str, path: &str) -> RingSlot {
        RingSlot {
            id: id.to_string(),
            label: label.to_string(),
            action: SlotAction::LaunchApp {
                target: path.to_string(),
                args: None,
                working_dir: None,
                match_exe: None,
                wake_hotkey: None,
            },
            enabled: true,
            icon_path: None,
            children: Vec::new(),
        }
    }

    fn mk_win(hwnd: isize, exe_path: &str, exe_name: &str, is_fg: bool, is_min: bool) -> WindowInfo {
        WindowInfo {
            hwnd,
            pid: hwnd as u32,
            title: exe_name.to_string(),
            exe_path: exe_path.to_string(),
            exe_name: exe_name.to_string(),
            is_minimized: is_min,
            is_foreground: is_fg,
        }
    }

    #[test]
    fn apply_usage_increment_decays_updates_slot_and_preserves_dismissed() {
        let mut map = HashMap::new();
        let t0 = 1_800_000_000.0;
        // 初始写入并标记 dismissed = true
        apply_usage_increment(&mut map, r"C:\Apps\Demo.exe", t0, 9); // slot 0（早晨）
        let key = normalize_path_key(r"C:\Apps\Demo.exe");
        map.get_mut(&key).unwrap().dismissed = true;

        // 7 天后（全局半衰期 1 次，时段半衰期 0.5 次）在晚间（20点，slot 2）再启动一次
        let t1 = t0 + HALF_LIFE_SECS;
        apply_usage_increment(&mut map, r"c:/apps/demo.exe/", t1, 20);

        let entry = map.get(&key).unwrap();
        assert!(entry.dismissed, "increment must not clear dismissed flag");
        assert!((entry.score.unwrap() - 1.5).abs() < 1e-6);
        assert!((entry.count.unwrap() - 2.0).abs() < 1e-6);
        assert_eq!(entry.last, Some(t1));
        assert_eq!(entry.slots.len(), 4);
        let expected_slot0 = 0.5f64.powf(0.5);
        assert!((entry.slots[0] - expected_slot0).abs() < 1e-6);
        assert!((entry.slots[2] - 1.0).abs() < 1e-6);
        assert!((entry.slots[1] - 0.0).abs() < 1e-6);
    }

    #[test]
    fn local_only_recommendations_rank_by_time_slot() {
        let now = 1_800_000_000.0;
        let mut map = HashMap::new();
        for _ in 0..4 {
            apply_usage_increment(&mut map, r"C:\Apps\Alpha.exe", now - 300.0, 8);
        }
        apply_usage_increment(&mut map, r"C:\Apps\Beta.exe", now - 300.0, 8);
        for _ in 0..5 {
            apply_usage_increment(&mut map, r"C:\Apps\Beta.exe", now - 300.0, 20);
        }
        let local_json = serde_json::to_string(&map).unwrap();
        let slots = vec![
            mk_slot("s1", "Alpha", r"C:\Apps\Alpha.exe"),
            mk_slot("s2", "Beta", r"C:\Apps\Beta.exe"),
        ];

        let morning =
            compute_fused_recommendations(Some(&local_json), None, &slots, &[], now, 9, 8);
        assert_eq!(morning.len(), 2);
        assert_eq!(morning[0].id, "hub-rec:s1");
        assert_eq!(morning[1].id, "hub-rec:s2");

        let evening =
            compute_fused_recommendations(Some(&local_json), None, &slots, &[], now, 20, 8);
        assert_eq!(evening.len(), 2);
        assert_eq!(evening[0].id, "hub-rec:s2");
        assert_eq!(evening[1].id, "hub-rec:s1");
    }

    #[test]
    fn fused_recommendations_sum_both_sources_and_block_dismissed_from_either_side() {
        let now = 1_800_000_000.0;
        let local_json = serde_json::json!({
            r"c:\apps\combo.exe": {
                "score": 1.0, "count": 1.0, "slots": [0.0, 0.0, 2.0, 0.0], "last": now - 60.0
            },
            r"c:\apps\solo.exe": {
                "score": 2.0, "count": 2.0, "slots": [0.0, 0.0, 3.0, 0.0], "last": now - 60.0
            },
            r"c:\apps\block_local.exe": {
                "score": 0.0, "count": 0.0, "slots": [0.0, 0.0, 0.0, 0.0], "last": now - 60.0, "dismissed": true
            },
            r"c:\apps\block_stacky.exe": {
                "score": 20.0, "count": 20.0, "slots": [20.0, 20.0, 20.0, 20.0], "last": now - 60.0
            }
        })
        .to_string();
        let stacky_json = serde_json::json!({
            r"c:\apps\combo.exe": {
                "score": 3.0, "count": 3.0, "slots": [0.0, 0.0, 4.0, 0.0], "last": now - 60.0
            },
            r"c:\apps\block_local.exe": {
                "score": 20.0, "count": 20.0, "slots": [20.0, 20.0, 20.0, 20.0], "last": now - 60.0
            },
            r"c:\apps\block_stacky.exe": {
                "score": 20.0, "count": 20.0, "slots": [20.0, 20.0, 20.0, 20.0], "last": now - 60.0, "dismissed": true
            }
        })
        .to_string();

        let slots = vec![
            mk_slot("s1", "Solo", r"C:\Apps\solo.exe"),
            mk_slot("s2", "Combo", r"C:\Apps\combo.exe"),
            mk_slot("s3", "BlockLocal", r"C:\Apps\block_local.exe"),
            mk_slot("s4", "BlockStacky", r"C:\Apps\block_stacky.exe"),
        ];

        let recs = compute_fused_recommendations(
            Some(&local_json),
            Some(&stacky_json),
            &slots,
            &[],
            now,
            20,
            8,
        );
        assert_eq!(recs.len(), 2);
        // Combo 双源叠加分 > Solo 单源分
        assert_eq!(recs[0].label, "Combo");
        assert_eq!(recs[1].label, "Solo");
    }

    #[test]
    fn cold_start_falls_back_to_running_windows_and_history_takes_priority() {
        let now = 1_800_000_000.0;
        let slots = vec![
            mk_slot("s1", "MinApp", r"C:\Apps\min.exe"),
            mk_slot("s2", "NormalApp", r"C:\Apps\normal.exe"),
            mk_slot("s3", "FgApp", r"C:\Apps\fg.exe"),
            mk_slot("s4", "DismissedRunning", r"C:\Apps\dismissed.exe"),
            mk_slot("s5", "IdleApp", r"C:\Apps\idle.exe"),
        ];
        let wins = vec![
            mk_win(1, r"C:\Apps\min.exe", "min.exe", false, true),
            mk_win(2, r"C:\Apps\normal.exe", "normal.exe", false, false),
            mk_win(3, r"C:\Apps\fg.exe", "fg.exe", true, false),
            mk_win(4, r"C:\Apps\dismissed.exe", "dismissed.exe", true, false),
        ];
        let dismissed_json = serde_json::json!({
            r"c:\apps\dismissed.exe": { "dismissed": true }
        })
        .to_string();

        // 无历史分时兜底到运行窗口：前台 > 未最小化 > 最小化，且尊重 dismissed
        let cold = compute_fused_recommendations(
            Some(&dismissed_json),
            None,
            &slots,
            &wins,
            now,
            14,
            8,
        );
        let cold_labels: Vec<&str> = cold.iter().map(|s| s.label.as_str()).collect();
        assert_eq!(cold_labels, vec!["FgApp", "NormalApp", "MinApp"]);

        // 一旦产生真实历史分，立即优先真实使用习惯而不再掺入冷启动窗口
        let hist_json = serde_json::json!({
            r"c:\apps\idle.exe": {
                "score": 1.0, "count": 1.0, "slots": [0.0, 1.0, 0.0, 0.0], "last": now - 10.0
            }
        })
        .to_string();
        let warm = compute_fused_recommendations(
            Some(&hist_json),
            None,
            &slots,
            &wins,
            now,
            14,
            8,
        );
        assert_eq!(warm.len(), 1);
        assert_eq!(warm[0].label, "IdleApp");
    }

    #[test]
    fn filters_docs_noise_and_deduplicates_paths() {
        let now = 1_800_000_000.0;
        let stats = serde_json::json!({
            r"c:\apps\app.exe": { "score": 5.0, "slots": [5.0, 5.0, 5.0, 5.0], "last": now - 10.0 },
            r"c:\apps\notes.txt": { "score": 50.0, "slots": [50.0, 50.0, 50.0, 50.0], "last": now - 10.0 },
            r"c:\apps\uninstall.exe": { "score": 50.0, "slots": [50.0, 50.0, 50.0, 50.0], "last": now - 10.0 }
        })
        .to_string();
        let slots = vec![
            RingSlot {
                id: "group".to_string(),
                label: "常用".to_string(),
                action: SlotAction::OpenPath {
                    path: r"C:\Apps".to_string(),
                },
                enabled: true,
                icon_path: None,
                children: vec![
                    mk_slot("c1", "MainApp", r"C:\Apps\app.exe"),
                    mk_slot("c2", "MainAppDup", r"c:/apps/APP.exe/"),
                    mk_slot("c3", "Notes", r"C:\Apps\notes.txt"),
                    mk_slot("c4", "Uninst", r"C:\Apps\uninstall.exe"),
                ],
            },
        ];

        let recs = compute_fused_recommendations(Some(&stats), None, &slots, &[], now, 10, 8);
        assert_eq!(recs.len(), 1);
        assert_eq!(recs[0].id, "hub-rec:c1");
    }

    #[test]
    fn disk_helpers_record_dismiss_and_reset_atomically_in_tempdir() {
        let dir = tempdir().unwrap();
        let cfg_path = dir.path().join("config.json");
        let stats_path = resolve_local_usage_stats_path(&cfg_path);
        assert_eq!(stats_path, dir.path().join("usage_stats.json"));
        assert_eq!(
            resolve_local_usage_stats_path(Path::new("config.json")),
            PathBuf::from("usage_stats.json")
        );

        assert!(!reset_local_usage_stats(&stats_path).unwrap());

        record_app_usage(&stats_path, r"C:\Apps\Tool.exe");
        assert!(stats_path.is_file());
        let after_record = load_usage_map(&stats_path);
        let key = normalize_path_key(r"C:\Apps\Tool.exe");
        assert_eq!(after_record.get(&key).unwrap().count, Some(1.0));
        assert!(!after_record.get(&key).unwrap().dismissed);

        assert!(dismiss_recommendation(&stats_path, "   ").is_err());
        dismiss_recommendation(&stats_path, r"c:/apps/tool.exe").unwrap();
        let after_dismiss = load_usage_map(&stats_path);
        assert!(after_dismiss.get(&key).unwrap().dismissed);

        // 关闭推荐开关时 load_recommendations 应直接返回空列表
        let mut cfg = AppConfig::default();
        cfg.recommendation.enabled = false;
        cfg.stacky.config_path = Some(dir.path().join("no_stacky.json").to_string_lossy().into());
        let slots = vec![mk_slot("s1", "Tool", r"C:\Apps\Tool.exe")];
        assert!(load_recommendations(&cfg_path, &cfg, &slots, &[], 8).is_empty());

        assert!(reset_local_usage_stats(&stats_path).unwrap());
        assert!(!stats_path.exists());
        assert!(!reset_local_usage_stats(&stats_path).unwrap());
    }

    #[test]
    fn parser_handles_bom_partial_corruption_and_merges_duplicate_keys_deterministically() {
        let t0 = 1_800_000_000.0;
        let t1 = t0 + HALF_LIFE_SECS;

        // 1. UTF-8 BOM + 单条损坏对象 + slots 中含 null/字符串：健康记录与 dismissed 必须保留
        let bom_and_partial = format!(
            "\u{feff}{}",
            serde_json::json!({
                r"c:\apps\healthy.exe": {
                    "score": 3.0,
                    "count": 3.0,
                    "slots": [2.0, null, "bad", 1.0],
                    "last": t1,
                    "dismissed": true
                },
                r"c:\apps\broken.exe": "not-an-object",
                r"c:\apps\bad_fields.exe": {
                    "score": "oops",
                    "count": 2.0,
                    "slots": [0.0, 2.0, 0.0, 0.0],
                    "last": t1
                }
            })
        );
        let parsed = parse_normalized_usage_map(&bom_and_partial);
        let healthy = parsed.get(&normalize_path_key(r"C:\Apps\healthy.exe")).unwrap();
        assert!(healthy.dismissed);
        assert_eq!(healthy.score, Some(3.0));
        assert_eq!(healthy.slots, vec![2.0, 0.0, 0.0, 1.0]);
        assert!(!parsed.contains_key(&normalize_path_key(r"C:\Apps\broken.exe")));
        let bad_fields = parsed
            .get(&normalize_path_key(r"C:\Apps\bad_fields.exe"))
            .unwrap();
        assert_eq!(bad_fields.score, None);
        assert_eq!(bad_fields.count, Some(2.0));

        // 2. 写盘不覆盖健康条目，且输出按键名排序确定
        let dir = tempdir().unwrap();
        let stats_path = dir.path().join("usage_stats.json");
        fs::write(&stats_path, &bom_and_partial).unwrap();
        record_app_usage(&stats_path, r"C:\Apps\zeta.exe");
        let after = load_usage_map(&stats_path);
        assert!(after
            .get(&normalize_path_key(r"C:\Apps\healthy.exe"))
            .unwrap()
            .dismissed);
        let raw_saved = fs::read_to_string(&stats_path).unwrap();
        let pos_bad = raw_saved.find("bad_fields.exe").unwrap();
        let pos_healthy = raw_saved.find("healthy.exe").unwrap();
        let pos_zeta = raw_saved.find("zeta.exe").unwrap();
        assert!(pos_bad < pos_healthy && pos_healthy < pos_zeta);

        // 3. 重复归一化键按时间衰减合并，顺序无关且不丢失计数与屏蔽状态
        let dup_json = serde_json::json!({
            r"C:\Apps\Dup.exe": {
                "score": 4.0, "count": 4.0, "slots": [4.0, 0.0, 0.0, 0.0], "last": t0
            },
            r"c:/apps/dup.exe/": {
                "score": 2.0, "count": 2.0, "slots": [0.0, 0.0, 2.0, 0.0], "last": t1, "dismissed": true
            }
        })
        .to_string();
        let merged_map = parse_normalized_usage_map(&dup_json);
        let dup = merged_map.get(&normalize_path_key(r"C:\Apps\Dup.exe")).unwrap();
        assert!(dup.dismissed);
        assert!((dup.score.unwrap() - 4.0).abs() < 1e-6);
        assert!((dup.count.unwrap() - 6.0).abs() < 1e-6);
        assert_eq!(dup.last, Some(t1));
        assert!((dup.slots[0] - 4.0 * 0.5f64.powf(0.5)).abs() < 1e-6);
        assert!((dup.slots[2] - 2.0).abs() < 1e-6);
    }

    #[test]
    fn cold_start_matches_target_when_match_exe_is_supplementary_and_skips_disabled_slots() {
        let now = 1_800_000_000.0;
        let mut disabled_dup = mk_slot("s1", "DisabledFirst", r"C:\Apps\Foo.exe");
        disabled_dup.enabled = false;
        let enabled_with_extra = RingSlot {
            id: "s2".to_string(),
            label: "Foo".to_string(),
            action: SlotAction::LaunchApp {
                target: r"C:\Apps\Foo.exe".to_string(),
                args: None,
                working_dir: None,
                match_exe: Some("FooHelper.exe".to_string()),
                wake_hotkey: None,
            },
            enabled: true,
            icon_path: None,
            children: Vec::new(),
        };
        let wins = vec![mk_win(10, r"C:\Apps\Foo.exe", "foo.exe", true, false)];

        let recs = compute_fused_recommendations(
            None,
            None,
            &[disabled_dup, enabled_with_extra],
            &wins,
            now,
            15,
            8,
        );
        assert_eq!(recs.len(), 1);
        assert_eq!(recs[0].id, "hub-rec:s2");
    }

    #[test]
    fn recommendation_source_mode_switches_between_auto_local_only_and_stacky_only() {
        let now = 1_800_000_000.0;
        let local_json = serde_json::json!({
            r"c:\apps\local_top.exe": {
                "score": 8.0, "count": 8.0, "slots": [0.0, 0.0, 8.0, 0.0], "last": now - 60.0
            },
            r"c:\apps\stacky_top.exe": {
                "score": 1.0, "count": 1.0, "slots": [0.0, 0.0, 1.0, 0.0], "last": now - 60.0
            },
            r"c:\apps\local_muted.exe": {
                "score": 0.0, "dismissed": true
            }
        })
        .to_string();
        let stacky_json = serde_json::json!({
            r"c:\apps\stacky_top.exe": {
                "score": 12.0, "count": 12.0, "slots": [0.0, 0.0, 12.0, 0.0], "last": now - 60.0
            },
            r"c:\apps\local_muted.exe": {
                "score": 20.0, "count": 20.0, "slots": [0.0, 0.0, 20.0, 0.0], "last": now - 60.0
            },
            r"c:\apps\local_top.exe": {
                "score": 0.0, "dismissed": true
            }
        })
        .to_string();

        let slots = vec![
            mk_slot("s1", "LocalTop", r"C:\Apps\local_top.exe"),
            mk_slot("s2", "StackyTop", r"C:\Apps\stacky_top.exe"),
            mk_slot("s3", "LocalMuted", r"C:\Apps\local_muted.exe"),
        ];

        // Auto：双侧 dismissed 均拦截，仅剩 StackyTop
        let auto = compute_recommendations_with_source(
            RecommendationSourceMode::Auto,
            Some(&local_json),
            Some(&stacky_json),
            &slots,
            &[],
            now,
            20,
            8,
        );
        assert_eq!(auto.len(), 1);
        assert_eq!(auto[0].label, "StackyTop");

        // LocalOnly：忽略 Stacky 分数与 Stacky 侧 dismissed，LocalTop 排第一
        let local_only = compute_recommendations_with_source(
            RecommendationSourceMode::LocalOnly,
            Some(&local_json),
            Some(&stacky_json),
            &slots,
            &[],
            now,
            20,
            8,
        );
        assert_eq!(local_only.len(), 2);
        assert_eq!(local_only[0].label, "LocalTop");
        assert_eq!(local_only[1].label, "StackyTop");

        // StackyOnly：仅按 Stacky 分数排序，但仍尊重 OneRing 本地与 Stacky 两侧 dismissed
        let stacky_only = compute_recommendations_with_source(
            RecommendationSourceMode::StackyOnly,
            Some(&local_json),
            Some(&stacky_json),
            &slots,
            &[],
            now,
            20,
            8,
        );
        assert_eq!(stacky_only.len(), 1);
        assert_eq!(stacky_only[0].label, "StackyTop");
    }
}
