// lib.rs — 4階層ローカル永続ユーザー辞書ストア（案件 > クライアント > ユーザー共通 > 基本辞書）の実装モジュール
// 外部通信ゼロ・Unix 0600 パーミッション・アトミック置換書き込み・固有名詞デフォルトスコープ強制ガード・NDA 案件一括破棄を提供します。

pub use taibon_analyzer::UserDictOverlay;

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// ユーザー辞書のスコープ（適用範囲）階層。上から順に優先度が高い
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DictScope {
    /// 第1優先：特定案件（作品・収録単位）専用の辞書。NDA 終了時に一括破棄できる
    Project,
    /// 第2優先：特定クライアント（制作会社・企業）共通の辞書
    Client,
    /// 第3優先：ユーザー全案件共通の辞書（固有名詞の誤混入をデフォルトでブロック）
    GlobalUser,
}

impl DictScope {
    // スコープ種別を解析エンジンや UI に渡すための識別ラベル文字列へ変換する。引数なし → 戻り値: スコープ名
    pub fn as_label(self) -> &'static str {
        match self {
            DictScope::Project => "project",
            DictScope::Client => "client",
            DictScope::GlobalUser => "global_user",
        }
    }

    // 優先度スコアを返す（値が大きいほど強い）。引数なし → 戻り値: 優先度数値
    fn priority_rank(self) -> u8 {
        match self {
            DictScope::GlobalUser => 1,
            DictScope::Client => 2,
            DictScope::Project => 3,
        }
    }
}

/// クライアント（取引先・制作元）のメタデータレコード
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientRecord {
    pub id: String,
    pub name: String,
}

/// 案件（作品・台本プロジェクト）のメタデータレコード
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectRecord {
    pub id: String,
    pub client_id: String,
    pub name: String,
}

/// ユーザー辞書に永続化される単語登録1件分のレコード
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserDictEntry {
    pub id: String,
    pub scope: DictScope,
    pub client_id: Option<String>,
    pub project_id: Option<String>,
    pub surface: String,
    pub reading_hiragana: String,
    pub accent_nucleus: u8,
    pub is_proper_noun: bool,
    pub note: Option<String>,
    pub updated_at: String,
}

/// ユーザー辞書へ新規登録・上書き登録を行う際のリクエスト構造体
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisterEntryRequest {
    /// 明示スコープ（None の場合、固有名詞は Project または Client へ自動割当される）
    pub scope: Option<DictScope>,
    pub client_id: Option<String>,
    pub project_id: Option<String>,
    pub surface: String,
    pub reading_hiragana: String,
    pub accent_nucleus: u8,
    pub is_proper_noun: bool,
    /// 固有名詞を明示的に GlobalUser へ登録することを許可するか（既定 false で誤混入をブロック）
    #[serde(default)]
    pub allow_global_for_proper: bool,
    pub note: Option<String>,
}

/// NDA 案件一括破棄（purge_project）の実行結果レポート
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PurgeProjectReport {
    pub project_id: String,
    pub removed_project_record: bool,
    pub removed_entry_count: usize,
}

/// ユーザー辞書ストア操作時に発生し得るエラー種別
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DictStoreError {
    /// 入力値（表記・読み・ID 等）が不正または空
    InvalidInput(String),
    /// 固有名詞を許可フラグなしで GlobalUser へ登録しようとした（誤混入防止ガード）
    ProperNounGlobalForbidden(String),
    /// 固有名詞の登録に client_id も project_id も指定されていない
    ProperNounRequiresClientOrProject(String),
    /// ローカルファイル I/O（読込・書込・パーミッション設定）の失敗
    Io(String),
    /// JSON（データの書き方ルール）のパースまたはシリアライズ失敗
    Serde(String),
}

impl fmt::Display for DictStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DictStoreError::InvalidInput(m) => write!(f, "入力エラー: {m}"),
            DictStoreError::ProperNounGlobalForbidden(m) => {
                write!(f, "固有名詞スコープ保護エラー: {m}")
            }
            DictStoreError::ProperNounRequiresClientOrProject(m) => {
                write!(f, "固有名詞スコープ不足エラー: {m}")
            }
            DictStoreError::Io(m) => write!(f, "ファイル操作エラー: {m}"),
            DictStoreError::Serde(m) => write!(f, "JSON変換エラー: {m}"),
        }
    }
}

impl std::error::Error for DictStoreError {}

/// ローカル JSON ファイルに永続化されるデータ本体（スキーマバージョン付き）
#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedStoreData {
    schema_version: u32,
    clients: Vec<ClientRecord>,
    projects: Vec<ProjectRecord>,
    entries: Vec<UserDictEntry>,
}

impl Default for PersistedStoreData {
    fn default() -> Self {
        Self {
            schema_version: 1,
            clients: Vec::new(),
            projects: Vec::new(),
            entries: Vec::new(),
        }
    }
}

/// 4階層ローカル永続ユーザー辞書を管理するストア本体
pub struct UserDictStore {
    path: PathBuf,
    data: PersistedStoreData,
}

static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(1);

// 現在時刻の UNIX 秒（エポック秒）を文字列として生成する。引数なし → 戻り値: タイムスタンプ文字列
fn now_timestamp_string() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{secs}")
}

// 文字列をトリムして空なら None、中身があれば Some(String) を返す補助関数。s: Option<&str> → 戻り値: 正規化済み Option<String>
fn clean_opt(s: Option<&str>) -> Option<String> {
    s.map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned)
}

// Unix 環境（macOS / Linux）でファイル権限を 0600（所有者のみ読み書き可能）へ厳格設定する。path: 対象ファイル → 戻り値: Result
fn enforce_private_file_mode(path: &Path) -> Result<(), DictStoreError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = fs::Permissions::from_mode(0o600);
        fs::set_permissions(path, perms)
            .map_err(|e| DictStoreError::Io(format!("0600 権限設定に失敗: {e}")))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

impl UserDictStore {
    // ローカル JSON ファイルを開く（未存在なら空の辞書ファイルを 0600 権限で新規作成する）。path: 保存先パス → 戻り値: UserDictStore
    pub fn open_or_create(path: impl AsRef<Path>) -> Result<Self, DictStoreError> {
        let path_buf = path.as_ref().to_path_buf();
        if path_buf.exists() {
            let text = fs::read_to_string(&path_buf)
                .map_err(|e| DictStoreError::Io(format!("辞書ファイル読込失敗: {e}")))?;
            let data: PersistedStoreData = serde_json::from_str(&text)
                .map_err(|e| DictStoreError::Serde(format!("辞書 JSON パース失敗: {e}")))?;
            enforce_private_file_mode(&path_buf)?;
            Ok(Self {
                path: path_buf,
                data,
            })
        } else {
            let store = Self {
                path: path_buf,
                data: PersistedStoreData::default(),
            };
            store.save()?;
            Ok(store)
        }
    }

    // 現在の辞書内容を「一時ファイルへ 0600 権限で全量書き込み＋fsync → rename で瞬間置換」するアトミック保存。引数なし → 戻り値: Result
    pub fn save(&self) -> Result<(), DictStoreError> {
        // 書類を書き直すとき、原本に直接上書きせず清書した別紙と一瞬で差し替える（途中クラッシュで壊さない）工程
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|e| DictStoreError::Io(format!("親ディレクトリ作成失敗: {e}")))?;
            }
        }

        let json_bytes = serde_json::to_vec_pretty(&self.data)
            .map_err(|e| DictStoreError::Serde(format!("辞書 JSON シリアライズ失敗: {e}")))?;

        let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let file_name = self
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("user_dict.json");
        let tmp_path = self.path.with_file_name(format!(".{file_name}.tmp.{pid}.{seq}"));

        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }

        let mut tmp_file = opts
            .open(&tmp_path)
            .map_err(|e| DictStoreError::Io(format!("一時ファイル作成失敗: {e}")))?;
        if let Err(e) = tmp_file.write_all(&json_bytes).and_then(|_| tmp_file.sync_all()) {
            let _ = fs::remove_file(&tmp_path);
            return Err(DictStoreError::Io(format!("一時ファイル書込失敗: {e}")));
        }
        drop(tmp_file);

        enforce_private_file_mode(&tmp_path)?;
        fs::rename(&tmp_path, &self.path).map_err(|e| {
            let _ = fs::remove_file(&tmp_path);
            DictStoreError::Io(format!("アトミック置換 rename 失敗: {e}"))
        })?;
        enforce_private_file_mode(&self.path)?;
        Ok(())
    }

    // 保存先ファイルパスを返す。引数なし → 戻り値: &Path
    pub fn path(&self) -> &Path {
        &self.path
    }

    // クライアント一覧の参照を返す。引数なし → 戻り値: ClientRecord スライス
    pub fn clients(&self) -> &[ClientRecord] {
        &self.data.clients
    }

    // 案件一覧の参照を返す。引数なし → 戻り値: ProjectRecord スライス
    pub fn projects(&self) -> &[ProjectRecord] {
        &self.data.projects
    }

    // 登録済み全エントリの参照を返す。引数なし → 戻り値: UserDictEntry スライス
    pub fn entries(&self) -> &[UserDictEntry] {
        &self.data.entries
    }

    // クライアントを新規作成または名前更新して永続化する。id: クライアントID, name: クライアント名 → 戻り値: ClientRecord
    pub fn upsert_client(&mut self, id: &str, name: &str) -> Result<ClientRecord, DictStoreError> {
        let id = id.trim();
        let name = name.trim();
        if id.is_empty() || name.is_empty() {
            return Err(DictStoreError::InvalidInput(
                "クライアント ID と名称は空にできません".to_string(),
            ));
        }
        let rec = ClientRecord {
            id: id.to_string(),
            name: name.to_string(),
        };
        if let Some(existing) = self.data.clients.iter_mut().find(|c| c.id == id) {
            existing.name = rec.name.clone();
        } else {
            self.data.clients.push(rec.clone());
        }
        self.save()?;
        Ok(rec)
    }

    // 案件を新規作成または更新して永続化する。id: 案件ID, client_id: 所属クライアントID, name: 案件名 → 戻り値: ProjectRecord
    pub fn upsert_project(
        &mut self,
        id: &str,
        client_id: &str,
        name: &str,
    ) -> Result<ProjectRecord, DictStoreError> {
        let id = id.trim();
        let client_id = client_id.trim();
        let name = name.trim();
        if id.is_empty() || client_id.is_empty() || name.is_empty() {
            return Err(DictStoreError::InvalidInput(
                "案件 ID・クライアント ID・案件名は空にできません".to_string(),
            ));
        }
        let rec = ProjectRecord {
            id: id.to_string(),
            client_id: client_id.to_string(),
            name: name.to_string(),
        };
        if let Some(existing) = self.data.projects.iter_mut().find(|p| p.id == id) {
            existing.client_id = rec.client_id.clone();
            existing.name = rec.name.clone();
        } else {
            self.data.projects.push(rec.clone());
        }
        self.save()?;
        Ok(rec)
    }

    // 単語を4階層辞書へ登録・更新する（固有名詞の GlobalUser 誤混入防止ガード付き）。req: 登録リクエスト → 戻り値: 確定した UserDictEntry
    pub fn register_entry(
        &mut self,
        req: RegisterEntryRequest,
    ) -> Result<UserDictEntry, DictStoreError> {
        let surface = req.surface.trim().to_string();
        let reading_hiragana = req.reading_hiragana.trim().to_string();
        if surface.is_empty() || reading_hiragana.is_empty() {
            return Err(DictStoreError::InvalidInput(
                "表記（surface）と読み（reading_hiragana）は必須です".to_string(),
            ));
        }

        let project_id = clean_opt(req.project_id.as_deref());
        let mut client_id = clean_opt(req.client_id.as_deref());
        // project_id が指定されていて client_id が省略されている場合、登録済み案件メタから親クライアントを補完する
        if client_id.is_none() {
            if let Some(ref pid) = project_id {
                client_id = self
                    .data
                    .projects
                    .iter()
                    .find(|p| p.id == *pid)
                    .map(|p| p.client_id.clone());
            }
        }

        // 固有名詞デフォルトスコープ強制ガード：未指定なら必ず Project（無ければ Client）へ隔離し、無許可の GlobalUser 登録を拒否する工程
        let resolved_scope = if req.is_proper_noun {
            match req.scope {
                None => {
                    if project_id.is_some() {
                        DictScope::Project
                    } else if client_id.is_some() {
                        DictScope::Client
                    } else {
                        return Err(DictStoreError::ProperNounRequiresClientOrProject(
                            "固有名詞は案件（project_id）またはクライアント（client_id）を指定して登録してください".to_string(),
                        ));
                    }
                }
                Some(DictScope::GlobalUser) => {
                    if !req.allow_global_for_proper {
                        return Err(DictStoreError::ProperNounGlobalForbidden(
                            "固有名詞は他案件への漏えい・誤適用を防ぐため GlobalUser へ直接登録できません（allow_global_for_proper=true の明示許可が必要）".to_string(),
                        ));
                    }
                    DictScope::GlobalUser
                }
                Some(other) => other,
            }
        } else {
            match req.scope {
                Some(s) => s,
                None => {
                    if project_id.is_some() {
                        DictScope::Project
                    } else if client_id.is_some() {
                        DictScope::Client
                    } else {
                        DictScope::GlobalUser
                    }
                }
            }
        };

        // 確定したスコープに対して必須の親 ID（project_id / client_id）が揃っているか検証する
        let (final_client_id, final_project_id) = match resolved_scope {
            DictScope::Project => {
                if project_id.is_none() {
                    return Err(DictStoreError::InvalidInput(
                        "Project スコープには project_id の指定が必須です".to_string(),
                    ));
                }
                (client_id, project_id)
            }
            DictScope::Client => {
                if client_id.is_none() {
                    return Err(DictStoreError::InvalidInput(
                        "Client スコープには client_id の指定が必須です".to_string(),
                    ));
                }
                (client_id, None)
            }
            DictScope::GlobalUser => (None, None),
        };

        let updated_at = now_timestamp_string();
        let note = clean_opt(req.note.as_deref());

        // 同一スコープ・同一所属・同一表記が既に存在すれば上書き更新し、無ければ新規 ID を発行して追加する
        if let Some(existing) = self.data.entries.iter_mut().find(|e| {
            e.scope == resolved_scope
                && e.client_id == final_client_id
                && e.project_id == final_project_id
                && e.surface == surface
        }) {
            existing.reading_hiragana = reading_hiragana;
            existing.accent_nucleus = req.accent_nucleus;
            existing.is_proper_noun = req.is_proper_noun;
            existing.note = note;
            existing.updated_at = updated_at;
            let cloned = existing.clone();
            self.save()?;
            return Ok(cloned);
        }

        let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        let entry = UserDictEntry {
            id: format!("ude-{updated_at}-{seq}"),
            scope: resolved_scope,
            client_id: final_client_id,
            project_id: final_project_id,
            surface,
            reading_hiragana,
            accent_nucleus: req.accent_nucleus,
            is_proper_noun: req.is_proper_noun,
            note,
            updated_at,
        };
        self.data.entries.push(entry.clone());
        self.save()?;
        Ok(entry)
    }

    // 指定 ID の単語エントリを1件削除して永続化する。entry_id: エントリ ID → 戻り値: 削除できたら true
    pub fn delete_entry(&mut self, entry_id: &str) -> Result<bool, DictStoreError> {
        let before = self.data.entries.len();
        self.data.entries.retain(|e| e.id != entry_id);
        let removed = self.data.entries.len() < before;
        if removed {
            self.save()?;
        }
        Ok(removed)
    }

    // NDA 案件一括破棄：指定した project_id に紐づく全登録語と案件メタデータを完全削除する（他案件・クライアント・共通へは一切影響しない）。project_id: 破棄する案件ID → 戻り値: PurgeProjectReport
    pub fn purge_project(&mut self, project_id: &str) -> Result<PurgeProjectReport, DictStoreError> {
        let pid = project_id.trim();
        if pid.is_empty() {
            return Err(DictStoreError::InvalidInput(
                "purge_project には空でない project_id が必要です".to_string(),
            ));
        }

        // 秘密保持（NDA）終了後の書類シュレッダーのように、対象案件の単語と案件カードだけを完全に抜き取って消去する工程
        let before_entries = self.data.entries.len();
        self.data
            .entries
            .retain(|e| !(e.scope == DictScope::Project && e.project_id.as_deref() == Some(pid)));
        let removed_entry_count = before_entries - self.data.entries.len();

        let before_projects = self.data.projects.len();
        self.data.projects.retain(|p| p.id != pid);
        let removed_project_record = self.data.projects.len() < before_projects;

        self.save()?;
        Ok(PurgeProjectReport {
            project_id: pid.to_string(),
            removed_project_record,
            removed_entry_count,
        })
    }

    // 現在の (client_id, project_id) に対して「Project > Client > GlobalUser」の優先順位で実効オーバーレイ一覧を解決して返す。client_id: クライアントID, project_id: 案件ID → 戻り値: 解決済み UserDictOverlay 配列
    pub fn resolve_effective_overlays(
        &self,
        client_id: Option<&str>,
        project_id: Option<&str>,
    ) -> Vec<UserDictOverlay> {
        let pid = clean_opt(project_id);
        let mut cid = clean_opt(client_id);

        // project_id のみ渡された場合でも、所属クライアントの Client スコープ辞書が自動で効くように補完する
        if cid.is_none() {
            if let Some(ref p) = pid {
                cid = self
                    .data
                    .projects
                    .iter()
                    .find(|pr| pr.id == *p)
                    .map(|pr| pr.client_id.clone());
            }
        }

        // 透明なシートを GlobalUser → Client → Project の順に重ねるように、同じ表記は強い階層で上書き確定させる工程
        let mut best_by_surface: BTreeMap<String, (u8, UserDictOverlay)> = BTreeMap::new();

        for entry in &self.data.entries {
            let matches = match entry.scope {
                DictScope::GlobalUser => true,
                DictScope::Client => {
                    cid.is_some() && entry.client_id.as_deref() == cid.as_deref()
                }
                DictScope::Project => {
                    pid.is_some() && entry.project_id.as_deref() == pid.as_deref()
                }
            };
            if !matches {
                continue;
            }

            let rank = entry.scope.priority_rank();
            let replace = match best_by_surface.get(&entry.surface) {
                None => true,
                Some((prev_rank, _)) => rank >= *prev_rank,
            };
            if replace {
                best_by_surface.insert(
                    entry.surface.clone(),
                    (
                        rank,
                        UserDictOverlay {
                            surface: entry.surface.clone(),
                            reading_hiragana: entry.reading_hiragana.clone(),
                            accent_nucleus: entry.accent_nucleus,
                            scope_label: entry.scope.as_label().to_string(),
                            is_proper_noun: entry.is_proper_noun,
                        },
                    ),
                );
            }
        }

        best_by_surface.into_values().map(|(_, ov)| ov).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // テストごとに衝突しない一時ファイルパスを生成する補助関数。tag: テスト識別名 → 戻り値: PathBuf
    fn temp_store_path(tag: &str) -> PathBuf {
        let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "taibon_dict_store_test_{}_{}_{}.json",
            tag,
            std::process::id(),
            seq
        ))
    }

    // 4階層優先順位（Project > Client > GlobalUser）、Unix 0600 権限、およびファイル再読込永続化を検証するテスト
    #[test]
    fn test_four_tier_priority_and_0600_persistence() {
        let path = temp_store_path("priority");
        let _ = fs::remove_file(&path);

        let mut store = UserDictStore::open_or_create(&path).unwrap();
        store.upsert_client("cli-a", "テスト制作A").unwrap();
        store.upsert_project("prj-1", "cli-a", "架空案件1").unwrap();

        // 同じ表記「早急」を GlobalUser → Client → Project の3層へ異なる読み/核で登録
        store
            .register_entry(RegisterEntryRequest {
                scope: Some(DictScope::GlobalUser),
                client_id: None,
                project_id: None,
                surface: "早急".to_string(),
                reading_hiragana: "さっきゅう".to_string(),
                accent_nucleus: 0,
                is_proper_noun: false,
                allow_global_for_proper: false,
                note: Some("共通標準".to_string()),
            })
            .unwrap();
        store
            .register_entry(RegisterEntryRequest {
                scope: Some(DictScope::Client),
                client_id: Some("cli-a".to_string()),
                project_id: None,
                surface: "早急".to_string(),
                reading_hiragana: "そうきゅう".to_string(),
                accent_nucleus: 0,
                is_proper_noun: false,
                allow_global_for_proper: false,
                note: Some("クライアント指定".to_string()),
            })
            .unwrap();
        store
            .register_entry(RegisterEntryRequest {
                scope: Some(DictScope::Project),
                client_id: Some("cli-a".to_string()),
                project_id: Some("prj-1".to_string()),
                surface: "早急".to_string(),
                reading_hiragana: "そうきゅう".to_string(),
                accent_nucleus: 2,
                is_proper_noun: false,
                allow_global_for_proper: false,
                note: Some("案件特例".to_string()),
            })
            .unwrap();

        // Unix パーミッションが厳密に 0600 であることを検証
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "ユーザー辞書ファイルは 0600 権限で保存されるべきです");
        }

        // ディスクから再読込して優先順位を検証
        let reloaded = UserDictStore::open_or_create(&path).unwrap();

        // Project 指定時 → Project（核2）が勝つ
        let ov_prj = reloaded.resolve_effective_overlays(Some("cli-a"), Some("prj-1"));
        assert_eq!(ov_prj.len(), 1);
        assert_eq!(ov_prj[0].scope_label, "project");
        assert_eq!(ov_prj[0].accent_nucleus, 2);

        // Client のみ指定時 → Client（そうきゅう・核0）が勝つ
        let ov_cli = reloaded.resolve_effective_overlays(Some("cli-a"), None);
        assert_eq!(ov_cli.len(), 1);
        assert_eq!(ov_cli[0].scope_label, "client");
        assert_eq!(ov_cli[0].reading_hiragana, "そうきゅう");
        assert_eq!(ov_cli[0].accent_nucleus, 0);

        // 未指定時 → GlobalUser（さっきゅう・核0）が勝つ
        let ov_global = reloaded.resolve_effective_overlays(None, None);
        assert_eq!(ov_global.len(), 1);
        assert_eq!(ov_global[0].scope_label, "global_user");
        assert_eq!(ov_global[0].reading_hiragana, "さっきゅう");

        let _ = fs::remove_file(&path);
    }

    // 固有名詞デフォルトスコープ強制ガード（未指定→Project/Client自動割当、無許可GlobalUser拒否）を検証するテスト
    #[test]
    fn test_proper_noun_default_scope_guard() {
        let path = temp_store_path("proper_guard");
        let _ = fs::remove_file(&path);

        let mut store = UserDictStore::open_or_create(&path).unwrap();
        store.upsert_client("cli-1", "制作元1").unwrap();
        store.upsert_project("prj-1", "cli-1", "作品1").unwrap();

        // 1. allow_global_for_proper=false で GlobalUser へ固有名詞登録 → 必ずエラー
        let err = store
            .register_entry(RegisterEntryRequest {
                scope: Some(DictScope::GlobalUser),
                client_id: None,
                project_id: None,
                surface: "蒼月凪".to_string(),
                reading_hiragana: "そうげつなぎ".to_string(),
                accent_nucleus: 4,
                is_proper_noun: true,
                allow_global_for_proper: false,
                note: None,
            })
            .unwrap_err();
        assert!(matches!(err, DictStoreError::ProperNounGlobalForbidden(_)));

        // 2. scope=None かつ project_id あり → 自動で Project に割り当てられる
        let e_prj = store
            .register_entry(RegisterEntryRequest {
                scope: None,
                client_id: Some("cli-1".to_string()),
                project_id: Some("prj-1".to_string()),
                surface: "蒼月凪".to_string(),
                reading_hiragana: "そうげつなぎ".to_string(),
                accent_nucleus: 4,
                is_proper_noun: true,
                allow_global_for_proper: false,
                note: Some("主人公名".to_string()),
            })
            .unwrap();
        assert_eq!(e_prj.scope, DictScope::Project);

        // 3. scope=None かつ project_id なし・client_id あり → 自動で Client に割り当てられる
        let e_cli = store
            .register_entry(RegisterEntryRequest {
                scope: None,
                client_id: Some("cli-1".to_string()),
                project_id: None,
                surface: "星詠学園".to_string(),
                reading_hiragana: "ほしよみがくえん".to_string(),
                accent_nucleus: 4,
                is_proper_noun: true,
                allow_global_for_proper: false,
                note: None,
            })
            .unwrap();
        assert_eq!(e_cli.scope, DictScope::Client);

        // 4. scope=None で client_id も project_id も無し → エラーで拒否
        let err_missing = store
            .register_entry(RegisterEntryRequest {
                scope: None,
                client_id: None,
                project_id: None,
                surface: "無所属固有名".to_string(),
                reading_hiragana: "むしょぞく".to_string(),
                accent_nucleus: 0,
                is_proper_noun: true,
                allow_global_for_proper: false,
                note: None,
            })
            .unwrap_err();
        assert!(matches!(
            err_missing,
            DictStoreError::ProperNounRequiresClientOrProject(_)
        ));

        let _ = fs::remove_file(&path);
    }

    // NDA 案件一括破棄（purge_project）で対象案件の登録語と案件メタのみ完全消去され、他案件・クライアント・共通が無傷であることを検証するテスト
    #[test]
    fn test_nda_purge_project_isolates_deletion() {
        let path = temp_store_path("purge");
        let _ = fs::remove_file(&path);

        let mut store = UserDictStore::open_or_create(&path).unwrap();
        store.upsert_client("cli-1", "制作元1").unwrap();
        store.upsert_project("prj-nda", "cli-1", "NDA案件").unwrap();
        store.upsert_project("prj-keep", "cli-1", "継続案件").unwrap();

        // 4種のデータ（NDA案件2語、継続案件1語、クライアント1語、共通1語）を登録
        for (surf, read) in [("秘密役名", "ひみつやくめい"), ("極秘地名", "ごくひちめい")] {
            store
                .register_entry(RegisterEntryRequest {
                    scope: Some(DictScope::Project),
                    client_id: Some("cli-1".to_string()),
                    project_id: Some("prj-nda".to_string()),
                    surface: surf.to_string(),
                    reading_hiragana: read.to_string(),
                    accent_nucleus: 0,
                    is_proper_noun: true,
                    allow_global_for_proper: false,
                    note: None,
                })
                .unwrap();
        }
        store
            .register_entry(RegisterEntryRequest {
                scope: Some(DictScope::Project),
                client_id: Some("cli-1".to_string()),
                project_id: Some("prj-keep".to_string()),
                surface: "継続役名".to_string(),
                reading_hiragana: "けいぞくやくめい".to_string(),
                accent_nucleus: 0,
                is_proper_noun: true,
                allow_global_for_proper: false,
                note: None,
            })
            .unwrap();
        store
            .register_entry(RegisterEntryRequest {
                scope: Some(DictScope::Client),
                client_id: Some("cli-1".to_string()),
                project_id: None,
                surface: "社名略称".to_string(),
                reading_hiragana: "しゃめい".to_string(),
                accent_nucleus: 0,
                is_proper_noun: true,
                allow_global_for_proper: false,
                note: None,
            })
            .unwrap();
        store
            .register_entry(RegisterEntryRequest {
                scope: Some(DictScope::GlobalUser),
                client_id: None,
                project_id: None,
                surface: "重複".to_string(),
                reading_hiragana: "ちょうふく".to_string(),
                accent_nucleus: 0,
                is_proper_noun: false,
                allow_global_for_proper: false,
                note: None,
            })
            .unwrap();

        let rep = store.purge_project("prj-nda").unwrap();
        assert!(rep.removed_project_record);
        assert_eq!(rep.removed_entry_count, 2);

        // 再読込しても NDA 案件の単語・メタが一切残っておらず、他案件・クライアント・共通が全て残っていること
        let reloaded = UserDictStore::open_or_create(&path).unwrap();
        assert!(reloaded.projects().iter().all(|p| p.id != "prj-nda"));
        assert!(reloaded.projects().iter().any(|p| p.id == "prj-keep"));
        assert!(reloaded
            .entries()
            .iter()
            .all(|e| e.project_id.as_deref() != Some("prj-nda")));
        assert_eq!(reloaded.entries().len(), 3);

        let ov_keep = reloaded.resolve_effective_overlays(Some("cli-1"), Some("prj-keep"));
        assert_eq!(ov_keep.len(), 3);

        let _ = fs::remove_file(&path);
    }
}
