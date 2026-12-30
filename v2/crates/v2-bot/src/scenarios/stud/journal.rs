//! Local workshop transaction ledger. Write the unconfirmed debit before
//! returning Confirm, and only settle it after verified positive evidence.
use serde::{Deserialize, Serialize};
use std::{fs, io::{Read, Write}, path::{Path, PathBuf}, sync::Arc};

pub(super) type ConfigKey = (i32, i32, bool, i32, bool);
pub(super) type AccountReader = Arc<dyn Fn() -> Option<u32> + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Pending { BuyGk, BuyOutfield, Train }

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Record {
    pub version: u8,
    pub account: u32,
    pub mode: String,
    pub config: ConfigKey,
    pub training: bool,
    pub gk_left: i32,
    pub outfield_left: i32,
    pub train_remaining: i32,
    pub trained: i32,
    pub pending: Option<Pending>,
    /// The debit quota was durably met. Do not erase this receipt before
    /// queue checkpoint commit; a reopened batch must not repeat purchases.
    #[serde(default)]
    pub completed: bool,
}

impl Record {
    fn valid(&self, account: u32) -> bool {
        self.version == 1 && account != 0 && self.account == account
            && matches!(self.mode.as_str(), "intlstud" | "intlstudbuy" | "intlstudtrain")
            && (self.mode != "intlstudbuy" || !self.training)
            && (self.mode != "intlstudtrain" || self.training)
            && (0..=self.config.0.clamp(0,999)).contains(&self.gk_left)
            && (0..=self.config.1.clamp(0,999)).contains(&self.outfield_left)
            && (0..=if self.config.4 { 50 } else { self.config.3.clamp(0,999) }).contains(&self.train_remaining)
            && (0..=if self.config.4 { 50 } else { self.config.3.clamp(0,999) }).contains(&self.trained)
            && (self.config.4 || self.trained + self.train_remaining == self.config.3.clamp(0,999))
            && (!self.completed || self.pending.is_none()
                && if self.training {
                    (self.mode != "intlstud" || (self.gk_left == 0 && self.outfield_left == 0))
                        && (self.config.4 || self.train_remaining == 0)
                } else { self.gk_left == 0 && self.outfield_left == 0 })
            && match self.pending {
                Some(Pending::BuyGk) => !self.training && self.gk_left > 0,
                Some(Pending::BuyOutfield) => !self.training && self.outfield_left > 0,
                Some(Pending::Train) => self.training && self.train_remaining > 0,
                None => true,
            }
    }

    fn credit_pending(&mut self) -> Result<(), String> {
        match self.pending.take().ok_or("没有待核对的工坊交易")? {
            Pending::BuyGk => self.gk_left -= 1,
            Pending::BuyOutfield => self.outfield_left -= 1,
            Pending::Train => { self.train_remaining -= 1; self.trained += 1; }
        }
        Ok(())
    }
}

fn path(dir: &Path, account: u32) -> PathBuf {
    dir.join("stud-journal").join(format!("{account}.json"))
}

pub(super) fn load(dir:&Path, account:u32) -> Result<Option<Record>,String> {
    let f = match fs::File::open(path(dir,account)) {
        Ok(f) => f,
        Err(e) if e.kind()==std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("工坊交易记录无法读取".into()),
    };
    let mut bytes=Vec::new();
    f.take(8193).read_to_end(&mut bytes).map_err(|_|"工坊交易记录读取失败")?;
    if bytes.len()>8192 { return Err("工坊交易记录异常，未覆盖".into()); }
    let record:Record=serde_json::from_slice(&bytes).map_err(|_|"工坊交易记录损坏，未覆盖")?;
    if !record.valid(account) { return Err("工坊交易记录内容异常，未覆盖".into()); }
    Ok(Some(record))
}

pub(super) fn save(dir:&Path, record:&Record) -> Result<(),String> {
    if !record.valid(record.account) { return Err("工坊交易记录状态异常".into()); }
    let dest=path(dir,record.account);
    let parent=dest.parent().ok_or("工坊交易记录路径异常")?;
    fs::create_dir_all(parent).map_err(|_|"工坊交易记录目录无法建立")?;
    let tmp=dest.with_extension("tmp");
    let bytes=serde_json::to_vec(record).map_err(|_|"工坊交易记录无法序列化")?;
    let mut file=fs::File::create(&tmp).map_err(|_|"工坊交易记录无法写入")?;
    file.write_all(&bytes).and_then(|()|file.sync_all()).map_err(|_|"工坊交易记录写盘失败")?;
    drop(file);
    fs::rename(&tmp,&dest).map_err(|_|"工坊交易记录落盘失败")?;
    Ok(())
}

pub(super) fn clear(dir:&Path, account:u32) -> Result<(),String> {
    match fs::remove_file(path(dir,account)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind()==std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err("工坊交易记录清理失败".into()),
    }
}

pub(super) struct Binding {
    pub dir:PathBuf,
    pub account_reader:AccountReader,
    pub account:Option<u32>,
    pub dry_seen:bool,
}

impl Binding {
    pub fn verified_account(&self)->Result<u32,String> {
        let account=(self.account_reader)().filter(|&a|a!=0).ok_or("无法确认当前 Steam 账号，工坊交易未发送")?;
        if self.account.is_some_and(|bound|bound!=account) {
            return Err("工坊交易账号已发生变化，停止以避免跨账号操作".into());
        }
        Ok(account)
    }
}

/// No private account identifiers or paths are returned to UI/status.
#[derive(Debug, Clone, Serialize)]
pub struct StudGuardSummary {
    pub mode: String,
    pub config: (i32, i32, bool, i32, bool),
    pub training: bool,
    pub completed: bool,
    pub pending: Option<&'static str>,
    pub gk_left: i32,
    pub outfield_left: i32,
    pub train_remaining: i32,
    pub trained: i32,
}

pub fn guard_summary(dir:&Path, account:u32)->Result<Option<StudGuardSummary>,String> {
    Ok(load(dir,account)?.map(|r|StudGuardSummary {
        mode:r.mode,
        config:r.config,
        training:r.training,
        completed:r.completed,
        pending:r.pending.map(|p|match p { Pending::BuyGk=>"buy_gk", Pending::BuyOutfield=>"buy_outfield", Pending::Train=>"train" }),
        gk_left:r.gk_left,outfield_left:r.outfield_left,
        train_remaining:r.train_remaining,trained:r.trained,
    }))
}

/// Explicit manual reconciliation only: the caller must confirm with the human
/// whether the outstanding debit succeeded before invoking this function.
/// confirmed: debit succeeded; decrease remaining and credit exactly one.
/// false: debit did not happen; clear pending without touching counters.
pub fn reconcile_guard(dir:&Path, account:u32, confirmed:bool)->Result<(),String> {
    let mut record=load(dir,account)?.ok_or("没有工坊交易记录")?;
    if record.pending.is_none() { return Err("没有待核对的工坊交易".into()); }
    if confirmed { record.credit_pending()?; } else { record.pending=None; }
    save(dir,&record)
}

/// Explicitly start a new batch. Never discard unresolved debit evidence.
pub fn discard_reconciled_guard(dir:&Path, account:u32)->Result<(),String> {
    if load(dir,account)?.is_some_and(|record|record.pending.is_some()) {
        return Err("旧工坊交易尚未人工核对，不能开启新批次".into());
    }
    clear(dir,account)
}

/// Delete only the completed receipt corresponding to an already-durable
/// queue checkpoint. Absence is idempotent, and partial/foreign evidence is
/// never removed. Callers must first commit their exact completed task.
pub fn acknowledge_completed_guard(dir:&Path, account:u32, mode:&str, config:(i32,i32,bool,i32,bool)) -> Result<bool,String> {
    let Some(record) = load(dir,account)? else { return Ok(false); };
    if !record.completed || record.pending.is_some() || record.mode != mode || record.config != config {
        return Err("工坊完成记录与已提交队列任务不匹配，保留原记录".into());
    }
    clear(dir,account)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn durable_reconcile_counts_once_and_never_discards_pending() {
        let dir=std::env::temp_dir().join(format!("efb-stud-guard-{}-{}",std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let mut r=Record{version:1,account:1,mode:"intlstudbuy".into(),config:(1,2,false,1,false),
            training:false,gk_left:1,outfield_left:2,train_remaining:1,trained:0,pending:Some(Pending::BuyGk),completed:false};
        save(&dir,&r).unwrap();
        assert!(discard_reconciled_guard(&dir,1).is_err());
        assert!(load(&dir,2).unwrap().is_none());
        assert_eq!(guard_summary(&dir,1).unwrap().unwrap().pending,Some("buy_gk"));
        reconcile_guard(&dir,1,true).unwrap();
        let read=load(&dir,1).unwrap().unwrap();
        assert_eq!(read.gk_left,0);
        assert!(read.pending.is_none());
        assert!(reconcile_guard(&dir,1,true).is_err());
        r.gk_left=0;r.pending=Some(Pending::BuyOutfield);save(&dir,&r).unwrap();
        reconcile_guard(&dir,1,false).unwrap();
        assert_eq!(load(&dir,1).unwrap().unwrap().outfield_left,2);
        discard_reconciled_guard(&dir,1).unwrap();
        assert!(load(&dir,1).unwrap().is_none());
        fs::remove_dir(dir.join("stud-journal")).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn completion_acknowledgement_requires_exact_mode_config_and_completion() {
        let dir=std::env::temp_dir().join(format!("efb-stud-ack-{}-{}",std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let mut r=Record{version:1,account:1,mode:"intlstudbuy".into(),config:(1,2,false,1,false),
            training:false,gk_left:0,outfield_left:1,train_remaining:1,trained:0,pending:None,completed:false};
        save(&dir,&r).unwrap();
        assert!(acknowledge_completed_guard(&dir,1,&r.mode,r.config).is_err());
        assert_eq!(load(&dir,1).unwrap().unwrap().outfield_left,1);
        r.outfield_left=0;
        r.completed=true;
        save(&dir,&r).unwrap();
        assert!(acknowledge_completed_guard(&dir,1,"intlstud",r.config).is_err());
        assert!(acknowledge_completed_guard(&dir,1,&r.mode,(1,3,false,1,false)).is_err());
        assert!(!acknowledge_completed_guard(&dir,2,&r.mode,r.config).unwrap());
        assert!(load(&dir,1).unwrap().unwrap().completed);
        assert!(acknowledge_completed_guard(&dir,1,&r.mode,r.config).unwrap());
        assert!(!acknowledge_completed_guard(&dir,1,&r.mode,r.config).unwrap());
        fs::remove_dir(dir.join("stud-journal")).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn legacy_guard_without_completion_marker_preserves_progress() {
        let old = r#"{"version":1,"account":1,"mode":"intlstudtrain","config":[0,0,false,5,false],"training":true,"gk_left":0,"outfield_left":0,"train_remaining":3,"trained":2,"pending":null}"#;
        let record: Record = serde_json::from_str(old).unwrap();
        assert!(record.valid(1));
        assert!(!record.completed);
        assert_eq!(record.train_remaining,3);
        let mut corrupt=record;
        corrupt.completed=true;
        assert!(!corrupt.valid(1));
    }
}
