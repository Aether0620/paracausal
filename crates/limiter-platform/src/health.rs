//! Numbers about Limiter, Destiny and the PC, to find out what makes the game
//! slow. Only reads, and never asks for more rights than that needs.

use std::time::Duration;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{ERROR_SUCCESS, FILETIME, HANDLE, LUID};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_LARGE, PDH_HCOUNTER, PDH_HQUERY,
    PDH_MORE_DATA,
};
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetGuiResources, GetProcessHandleCount, GetProcessTimes, OpenProcess,
    GR_GDIOBJECTS, GR_USEROBJECTS, PROCESS_QUERY_LIMITED_INFORMATION,
};

use crate::game;
use crate::win::{own, raw};

/// Memory of one process, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessMemory {
    /// What only it uses.
    pub private: u64,
    /// What of it is in memory at the moment.
    pub working_set: u64,
}

/// Numbers about this process.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OwnNumbers {
    /// Open handles.
    pub handles: u32,
    /// GDI objects.
    pub gdi: u32,
    /// USER objects, such as windows.
    pub user: u32,
    /// Running threads.
    pub threads: u32,
    /// Processor time since its start.
    pub cpu: Duration,
}

/// The graphics card that the main screen is on. Memory in bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gpu {
    /// Such as `NVIDIA GeForce RTX 3070`.
    pub name: String,
    /// Memory of its own that all programs use together.
    pub used: Option<u64>,
    /// The part of it that this process uses.
    pub own: Option<u64>,
}

/// What [`measure`] found. Everything that could not be read is `None`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Health {
    /// Memory of this process.
    pub memory: Option<ProcessMemory>,
    /// The rest about this process.
    pub own: OwnNumbers,
    /// Memory of Destiny. `None` also while it does not run.
    pub game: Option<ProcessMemory>,
    /// Memory of the PC in bytes: in use, and all.
    pub system: Option<(u64, u64)>,
    /// The graphics card.
    pub gpu: Option<Gpu>,
}

/// Reads everything. Can take some hundredths of a second.
pub fn measure() -> Health {
    Health {
        // SAFETY: this handle is always valid and has nothing to close.
        memory: memory(unsafe { GetCurrentProcess() }),
        own: own_numbers(),
        game: game::find_game().ok().and_then(memory_of),
        system: system_memory(),
        gpu: gpu(),
    }
}

/// With the least rights there are. If they are not enough, there is no answer.
fn memory_of(pid: u32) -> Option<ProcessMemory> {
    // SAFETY: no pointers involved. The new handle is owned here.
    let process = own(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()? });
    memory(raw(&process))
}

fn memory(process: HANDLE) -> Option<ProcessMemory> {
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: size,
        ..Default::default()
    };
    let pointer = (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>();
    // SAFETY: the larger struct begins with the smaller one, and its size says
    // which one it is.
    unsafe { GetProcessMemoryInfo(process, pointer, size).ok()? };
    Some(ProcessMemory {
        private: counters.PrivateUsage as u64,
        working_set: counters.WorkingSetSize as u64,
    })
}

fn own_numbers() -> OwnNumbers {
    let mut handles = 0;
    let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: the handle is always valid, and so are the pointers for the calls.
    // What fails leaves a zero.
    let (gdi, user_objects) = unsafe {
        let process = GetCurrentProcess();
        let _ = GetProcessHandleCount(process, &mut handles);
        let _ = GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user);
        (
            GetGuiResources(process, GR_GDIOBJECTS),
            GetGuiResources(process, GR_USEROBJECTS),
        )
    };
    // In steps of 100 ns.
    let time = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
    OwnNumbers {
        handles,
        gdi,
        user: user_objects,
        threads: threads().unwrap_or_default(),
        cpu: Duration::from_micros((time(kernel) + time(user)) / 10),
    }
}

/// Threads of this process, from the list of processes.
fn threads() -> Option<u32> {
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: the snapshot is owned here, and the entry has its size set.
    unsafe {
        let list = own(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?);
        Process32FirstW(raw(&list), &mut entry).ok()?;
        while entry.th32ProcessID != std::process::id() {
            Process32NextW(raw(&list), &mut entry).ok()?;
        }
    }
    Some(entry.cntThreads)
}

fn system_memory() -> Option<(u64, u64)> {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: the struct is valid and has its size set.
    unsafe { GlobalMemoryStatusEx(&mut status).ok()? };
    let all = status.ullTotalPhys;
    Some((all.saturating_sub(status.ullAvailPhys), all))
}

fn gpu() -> Option<Gpu> {
    // SAFETY: plain calls. The interfaces are released when they are dropped.
    let card = unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        factory.EnumAdapters1(0).ok()?.GetDesc1().ok()?
    };
    let name = String::from_utf16_lossy(&card.Description);
    let card = luid(card.AdapterLuid);
    let process = format!("pid_{}_", std::process::id());
    let sum = |list: Option<Vec<(String, u64)>>, prefix: &str| {
        let list = list?.into_iter();
        let here = list.filter(|(name, _)| name.starts_with(prefix) && name.contains(&card));
        Some(here.map(|(_, bytes)| bytes).sum())
    };
    Some(Gpu {
        name: name.trim_end_matches('\0').trim().to_owned(),
        used: sum(counter(w!("\\GPU Adapter Memory(*)\\Dedicated Usage")), ""),
        own: sum(
            counter(w!("\\GPU Process Memory(*)\\Dedicated Usage")),
            &process,
        ),
    })
}

/// How the performance counters name a graphics card, in lower case.
fn luid(luid: LUID) -> String {
    format!("luid_0x{:08x}_0x{:08x}_", luid.HighPart, luid.LowPart)
}

/// Closes the query in every case.
struct Query(PDH_HQUERY);

impl Drop for Query {
    fn drop(&mut self) {
        // SAFETY: it was opened and is closed only here.
        unsafe { PdhCloseQuery(self.0) };
    }
}

/// All values of a Windows performance counter with their names, in lower case.
fn counter(path: PCWSTR) -> Option<Vec<(String, u64)>> {
    let ok = |result: u32| (result == ERROR_SUCCESS.0).then_some(());
    let (mut query, mut counter) = (PDH_HQUERY::default(), PDH_HCOUNTER::default());
    let (mut size, mut count) = (0, 0);
    // SAFETY: every pointer is valid for its call. The buffer has the size that
    // the first call asks for and the alignment of its items, which point to
    // texts inside of it.
    unsafe {
        ok(PdhOpenQueryW(PCWSTR::null(), 0, &mut query))?;
        let query = Query(query);
        ok(PdhAddEnglishCounterW(query.0, path, 0, &mut counter))?;
        ok(PdhCollectQueryData(query.0))?;
        let format = PDH_FMT_LARGE;
        let result = PdhGetFormattedCounterArrayW(counter, format, &mut size, &mut count, None);
        if result != PDH_MORE_DATA {
            return ok(result).map(|()| Vec::new());
        }
        let items = (size as usize).div_ceil(size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>());
        let mut buffer = vec![PDH_FMT_COUNTERVALUE_ITEM_W::default(); items];
        let pointer = Some(buffer.as_mut_ptr());
        ok(PdhGetFormattedCounterArrayW(
            counter, format, &mut size, &mut count, pointer,
        ))?;
        let values = buffer.iter().take(count as usize);
        let values = values.map(|item| {
            let name = item.szName.to_string().unwrap_or_default();
            let bytes = item.FmtValue.Anonymous.largeValue;
            (name.to_lowercase(), u64::try_from(bytes).unwrap_or(0))
        });
        Some(values.collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_numbers_of_this_process_are_plausible() {
        let health = measure();
        let memory = health.memory.unwrap();
        assert!(memory.private > 100_000 && memory.working_set > 100_000);
        assert!(health.own.handles > 0 && health.own.threads > 0);
        let (used, all) = health.system.unwrap();
        assert!(used > 0 && used < all);
        // Not every PC has a graphics card.
        if let Some(gpu) = health.gpu {
            assert!(!gpu.name.is_empty() && !gpu.name.contains('\0'));
            if let (Some(used), Some(own)) = (gpu.used, gpu.own) {
                assert!(own <= used, "{own} of {used}");
            }
        }
    }

    #[test]
    fn handles_that_stay_open_are_seen_and_measuring_leaves_none() {
        measure();
        let before = own_numbers().handles;
        let files: Vec<_> = (0..200)
            .map(|_| std::fs::File::open(std::env::current_exe().unwrap()).unwrap())
            .collect();
        assert!(own_numbers().handles >= before + 150);
        drop(files);
        for _ in 0..20 {
            measure();
        }
        // Other tests run at the same time.
        assert!(own_numbers().handles < before + 100);
    }

    #[test]
    fn another_process_can_be_asked_and_one_that_is_gone_has_no_answer() {
        let mut child = std::process::Command::new("cmd.exe")
            .args(["/c", "pause"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let memory = memory_of(child.id());
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(memory.unwrap().private > 0);
        assert_eq!(memory_of(u32::MAX - 3), None);
    }

    #[test]
    fn graphics_cards_are_named_as_in_the_counters() {
        let id = LUID {
            LowPart: 0xC9FF,
            HighPart: 0,
        };
        assert_eq!(luid(id), "luid_0x00000000_0x0000c9ff_");
    }
}
