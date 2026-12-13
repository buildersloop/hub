// メモリの使い方を数える：Hub 自身（画面の WebView2 を含む）と、セッションごと（claude と、その子のプロセス）。
// 画面に出して、重いセッションを見つけられるようにする（長い会話は、claude 自身が大きくなる。続きから再開すると、軽くなる）。
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

use crate::hub::Hub;

#[derive(Clone)]
struct Proc {
    parent: u32,
    name: String,
}

#[cfg(windows)]
fn processes() -> HashMap<u32, Proc> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    let mut out = HashMap::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return out;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut e);
        while ok != 0 {
            let n = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            out.insert(e.th32ProcessID, Proc { parent: e.th32ParentProcessID, name: String::from_utf16_lossy(&e.szExeFile[..n]) });
            ok = Process32NextW(snap, &mut e);
        }
        CloseHandle(snap);
    }
    out
}
#[cfg(not(windows))]
fn processes() -> HashMap<u32, Proc> {
    HashMap::new()
}

/// そのプロセスの専用のメモリ（プライベート。タスク マネージャーの「メモリ」に近い）バイト
#[cfg(windows)]
fn private_bytes(pid: u32) -> u64 {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return 0;
        }
        let mut c: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
        c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        let ok = GetProcessMemoryInfo(h, &mut c as *mut _ as *mut PROCESS_MEMORY_COUNTERS, c.cb);
        CloseHandle(h);
        if ok == 0 {
            0
        } else {
            c.PrivateUsage as u64
        }
    }
}
#[cfg(not(windows))]
fn private_bytes(_pid: u32) -> u64 {
    0
}

/// 親 pid → 子 pid の一覧の表を作る
fn build_kids(procs: &HashMap<u32, Proc>) -> HashMap<u32, Vec<u32>> {
    let mut kids: HashMap<u32, Vec<u32>> = HashMap::new();
    for (pid, p) in procs {
        if *pid != p.parent {
            kids.entry(p.parent).or_default().push(*pid);
        }
    }
    kids
}

/// root とその子孫（skip の木は除く）。親子の表を受け取る形
fn tree_with_kids(kids: &HashMap<u32, Vec<u32>>, root: u32, skip: &HashSet<u32>) -> Vec<u32> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    let mut seen = HashSet::new();
    while let Some(p) = stack.pop() {
        if !seen.insert(p) || skip.contains(&p) {
            continue;
        }
        out.push(p);
        if let Some(k) = kids.get(&p) {
            stack.extend(k);
        }
    }
    out
}

/// root とその子孫（skip の木は除く）
fn tree(procs: &HashMap<u32, Proc>, root: u32, skip: &HashSet<u32>) -> Vec<u32> {
    let kids = build_kids(procs);
    tree_with_kids(&kids, root, skip)
}

/// そのプロセス自身と、その子孫の pid の一覧（cmd を通して起動した claude を見つけるため）
pub fn process_tree(pid: u32) -> Vec<u32> {
    let procs = processes();
    tree(&procs, pid, &HashSet::new())
}

/// 複数のプロセスについて、それぞれ自身と子孫の pid の一覧を返す（スナップショットと親子の表は 1 回だけ）
pub fn process_trees(pids: &[Option<u32>]) -> Vec<Vec<u32>> {
    if pids.iter().all(|p| p.is_none()) {
        return vec![Vec::new(); pids.len()];
    }
    let procs = processes();
    let kids = build_kids(&procs);
    let empty = HashSet::new();
    pids.iter().map(|p| p.map(|pid| tree_with_kids(&kids, pid, &empty)).unwrap_or_default()).collect()
}

/// そのプロセスの子孫の数（端末の conhost は数えない）。休ませるかの判断に使う（裏で動くコマンド・サーバーがあれば増える）
pub fn descendant_count(pid: u32) -> usize {
    let procs = processes();
    tree(&procs, pid, &HashSet::new())
        .into_iter()
        .filter(|p| *p != pid)
        .filter(|p| procs.get(p).map(|x| !x.name.eq_ignore_ascii_case("conhost.exe") && !x.name.eq_ignore_ascii_case("OpenConsole.exe")).unwrap_or(false))
        .count()
}

const MB: f64 = 1024.0 * 1024.0;

pub fn report(hub: &Hub) -> Value {
    let procs = processes();
    let sessions = hub.ptys.running_pids();
    let roots: HashSet<u32> = sessions.iter().map(|(_, p)| *p).collect();
    let me = std::process::id();
    let kids = build_kids(&procs);
    let hub_tree = tree_with_kids(&kids, me, &roots);
    let sum = |pids: &[u32]| -> u64 { pids.iter().map(|p| private_bytes(*p)).sum() };
    let hub_bytes = sum(&hub_tree);
    let mut per = Vec::new();
    let mut all = hub_bytes;
    for (id, pid) in &sessions {
        let t = tree_with_kids(&kids, *pid, &HashSet::new());
        let b = sum(&t);
        all += b;
        let names: Vec<String> = t.iter().filter_map(|p| procs.get(p).map(|x| x.name.clone())).collect();
        per.push(json!({ "id": id, "mb": (b as f64 / MB).round(), "processes": t.len(), "names": names }));
    }
    json!({
        "hub": { "mb": (hub_bytes as f64 / MB).round(), "processes": hub_tree.len() },
        "sessions": per,
        "totalMb": (all as f64 / MB).round(),
    })
}
