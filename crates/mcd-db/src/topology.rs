//! Core-topology-aware worker-pool sizing.
//!
//! Policy: all P-cores (both SMT siblings), all but one E-core, no LP-E cores.
//! The spare cores keep the machine usable during a multi-minute run.
//!
//! std-only — one `imp` module per platform:
//!
//! | Platform | Topology | Affinity |
//! |---|---|---|
//! | Windows | `GetSystemCpuSetInformation` | `SetThreadSelectedCpuSets` |
//! | Linux | `/sys/devices/system/cpu` | `sched_setaffinity` |
//! | macOS | `sysctl hw.perflevel*` | none — sizing only |
//! | other | — | — |
//!
//! An unsupported platform or a homogeneous CPU yields no plan; the caller
//! keeps rayon's default sizing.

/// Core tier, ranked against the other cores in the same machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CoreKind {
    /// Slowest tier of a three-tier CPU: Intel LP E-cores.
    LowPower,
    /// Middle tier, or the slower half of a two-tier CPU.
    Efficiency,
    /// Fastest tier. Every core of a homogeneous CPU.
    Performance,
}

impl CoreKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Performance => "P",
            Self::Efficiency => "E",
            Self::LowPower => "LP-E",
        }
    }
}

/// One physical core.
#[derive(Debug, Clone)]
pub struct Core {
    pub kind: CoreKind,
    /// Logical CPUs (SMT siblings).
    pub threads: usize,
    /// OS affinity ids. Empty where the platform has no affinity control.
    pub cpus: Vec<u32>,
}

#[derive(Debug, Clone)]
pub struct Topology {
    pub cores: Vec<Core>,
}

/// A core before tiers are assigned. `class` is an opaque bigger-is-faster
/// rank; only its distinct values matter.
struct RawCore {
    class: u32,
    threads: usize,
    cpus: Vec<u32>,
}

impl Topology {
    /// `None` if the platform is unsupported or the query failed.
    pub fn detect() -> Option<Self> {
        let raw = imp::detect()?;
        if raw.is_empty() {
            return None;
        }
        Some(classify(raw))
    }

    pub fn count(&self, kind: CoreKind) -> usize {
        self.cores.iter().filter(|c| c.kind == kind).count()
    }

    /// `None` for a homogeneous CPU — no slow tier to spare.
    pub fn plan(&self) -> Option<WorkerPlan> {
        let perf = self.tier(CoreKind::Performance);
        let eff = self.tier(CoreKind::Efficiency);
        let low = self.tier(CoreKind::LowPower);
        if eff.is_empty() && low.is_empty() {
            return None;
        }

        let eff_used = eff.len().saturating_sub(1);
        let selected: Vec<&Core> = perf
            .iter()
            .chain(eff.iter().take(eff_used))
            .copied()
            .collect();
        let threads: usize = selected.iter().map(|c| c.threads.max(1)).sum();
        if threads == 0 {
            return None;
        }

        // Pin only if every selected core reported ids — a partial mask would
        // confine the pool to a subset of its own cores.
        let cpus: Vec<u32> = if selected.iter().all(|c| !c.cpus.is_empty()) {
            selected
                .iter()
                .flat_map(|c| c.cpus.iter().copied())
                .collect()
        } else {
            Vec::new()
        };

        let summary = format!(
            "{threads} workers on {}P + {}E of {}P/{}E/{}LP-E ({})",
            perf.len(),
            eff_used,
            perf.len(),
            eff.len(),
            low.len(),
            if cpus.is_empty() {
                "unpinned"
            } else {
                "pinned"
            },
        );
        Some(WorkerPlan {
            threads,
            cpus,
            summary,
        })
    }

    fn tier(&self, kind: CoreKind) -> Vec<&Core> {
        self.cores.iter().filter(|c| c.kind == kind).collect()
    }
}

#[derive(Debug, Clone)]
pub struct WorkerPlan {
    pub threads: usize,
    /// Affinity set for every worker. Empty means do not pin.
    pub cpus: Vec<u32>,
    /// One-line rationale for the log.
    pub summary: String,
}

/// Rank cores into tiers: highest rank is `Performance`, the lowest of three
/// or more is `LowPower`, the rest `Efficiency`. One distinct rank means a
/// homogeneous CPU.
///
/// Windows resolves all three tiers on Meteor/Arrow Lake. Linux only splits
/// `intel_core` from `intel_atom` unless `cpu_capacity` is also present, so
/// LP-E cores fold into the E tier and one of them is spared instead.
fn classify(raw: Vec<RawCore>) -> Topology {
    let mut ranks: Vec<u32> = raw.iter().map(|c| c.class).collect();
    ranks.sort_unstable();
    ranks.dedup();
    let top = *ranks.last().expect("caller checked non-empty");
    let bottom = ranks[0];
    let tiers = ranks.len();

    let cores = raw
        .into_iter()
        .map(|c| Core {
            kind: if c.class == top {
                CoreKind::Performance
            } else if tiers >= 3 && c.class == bottom {
                CoreKind::LowPower
            } else {
                CoreKind::Efficiency
            },
            threads: c.threads,
            cpus: c.cpus,
        })
        .collect();
    Topology { cores }
}

/// Confine the calling thread to `cpus`. `false` if unsupported or it failed.
pub fn pin_current_thread(cpus: &[u32]) -> bool {
    !cpus.is_empty() && imp::pin_current_thread(cpus)
}

// ─────────────────────────── rayon glue (feature `pool`) ─────────────────────

/// Configure rayon's global pool from the topology. Idempotent — the first
/// caller wins, later ones report the existing pool. Returns the line to log.
///
/// An explicit `jobs` count overrides the policy and is not pinned.
#[cfg(feature = "pool")]
pub fn configure_global_pool(jobs: Option<usize>) -> String {
    let plan = match jobs.filter(|&n| n > 0) {
        Some(n) => Some(WorkerPlan {
            threads: n,
            cpus: Vec::new(),
            summary: format!("{n} workers (--jobs override)"),
        }),
        None => Topology::detect().and_then(|t| t.plan()),
    };
    let Some(plan) = plan else {
        return format!(
            "{} workers (one per logical CPU)",
            rayon::current_num_threads()
        );
    };

    let mut builder = rayon::ThreadPoolBuilder::new().num_threads(plan.threads);
    if !plan.cpus.is_empty() {
        let cpus = plan.cpus.clone();
        builder = builder.start_handler(move |_| {
            pin_current_thread(&cpus);
        });
    }
    match builder.build_global() {
        Ok(()) => plan.summary,
        Err(_) => format!(
            "{} workers (pool already configured)",
            rayon::current_num_threads()
        ),
    }
}

// ────────────────────────────── Windows ──────────────────────────────────────

#[cfg(windows)]
mod imp {
    //! CPU sets carry the affinity id, core index and efficiency class in one
    //! call, and unlike a 64-bit mask they span processor groups.
    //!
    //! Rank is `EfficiencyClass`, tie-broken by `LastLevelCacheIndex`: on
    //! Meteor/Arrow Lake, E and LP-E cores share efficiency class 0 and only
    //! the LP-E ones sit off the compute tile's L3. `SchedulingClass` looks
    //! like the better discriminator but moves at runtime — P-cores drop from
    //! 2 to 1 between calls — so it is not used.

    use super::RawCore;
    use std::collections::{BTreeMap, HashMap};
    use std::ffi::c_void;
    use std::ptr;

    /// `SYSTEM_CPU_SET_INFORMATION`, `CpuSet` union arm inlined. 32 bytes.
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct SystemCpuSetInformation {
        size: u32,
        kind: u32,
        id: u32,
        group: u16,
        logical_processor_index: u8,
        core_index: u8,
        last_level_cache_index: u8,
        numa_node_index: u8,
        efficiency_class: u8,
        all_flags: u8,
        scheduling_class: u32,
        allocation_tag: u64,
    }

    /// The only `CPU_SET_INFORMATION_TYPE`.
    const CPU_SET_INFORMATION: u32 = 0;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn GetCurrentThread() -> *mut c_void;
        fn GetSystemCpuSetInformation(
            information: *mut u8,
            buffer_length: u32,
            returned_length: *mut u32,
            process: *mut c_void,
            flags: u32,
        ) -> i32;
        fn SetThreadSelectedCpuSets(
            thread: *mut c_void,
            cpu_set_ids: *const u32,
            cpu_set_id_count: u32,
        ) -> i32;
    }

    /// One physical core: efficiency class, LLC index, CPU-set ids.
    struct Entry {
        efficiency: u8,
        llc: u8,
        cpus: Vec<u32>,
    }

    pub fn detect() -> Option<Vec<RawCore>> {
        let buf = query()?;

        let mut cores: BTreeMap<(u16, u8), Entry> = BTreeMap::new();
        let mut off = 0usize;
        while off + size_of::<SystemCpuSetInformation>() <= buf.len() {
            // Nothing in a `Vec<u8>` is 8-aligned.
            let entry: SystemCpuSetInformation =
                unsafe { ptr::read_unaligned(buf.as_ptr().add(off).cast()) };
            let size = entry.size as usize;
            if size < size_of::<SystemCpuSetInformation>() {
                break; // a zero size would spin forever
            }
            if entry.kind == CPU_SET_INFORMATION {
                cores
                    .entry((entry.group, entry.core_index))
                    .or_insert_with(|| Entry {
                        efficiency: entry.efficiency_class,
                        llc: entry.last_level_cache_index,
                        cpus: Vec::new(),
                    })
                    .cpus
                    .push(entry.id);
            }
            off += size;
        }

        let cores: Vec<Entry> = cores.into_values().collect();
        let demoted = off_tile_llcs(&cores);
        Some(
            cores
                .into_iter()
                .map(|c| RawCore {
                    class: u32::from(c.efficiency) << 1
                        | u32::from(!demoted.contains(&(c.efficiency, c.llc))),
                    threads: c.cpus.len(),
                    cpus: c.cpus,
                })
                .collect(),
        )
    }

    /// LLC indices holding a strict minority of their efficiency class — the
    /// SoC-tile cache the LP-E cores hang off.
    ///
    /// Only meaningful on a hybrid CPU, so a machine reporting one efficiency
    /// class demotes nothing; that keeps a multi-socket server, whose sockets
    /// are separate LLCs of equal size, out of it.
    fn off_tile_llcs(cores: &[Entry]) -> Vec<(u8, u8)> {
        let mut classes: Vec<u8> = cores.iter().map(|c| c.efficiency).collect();
        classes.sort_unstable();
        classes.dedup();
        if classes.len() < 2 {
            return Vec::new();
        }

        let mut demoted = Vec::new();
        for class in classes {
            let mut counts: HashMap<u8, usize> = HashMap::new();
            for core in cores.iter().filter(|c| c.efficiency == class) {
                *counts.entry(core.llc).or_default() += 1;
            }
            let Some(&top) = counts.values().max() else {
                continue;
            };
            // A tie means no majority to be off to one side of.
            if counts.values().filter(|&&n| n == top).count() != 1 {
                continue;
            }
            demoted.extend(
                counts
                    .iter()
                    .filter(|(_, &n)| n < top)
                    .map(|(&llc, _)| (class, llc)),
            );
        }
        demoted
    }

    /// Size the buffer, then fill it. The first call is expected to fail with
    /// `ERROR_INSUFFICIENT_BUFFER`; only `returned_length` matters.
    fn query() -> Option<Vec<u8>> {
        let mut needed: u32 = 0;
        unsafe {
            GetSystemCpuSetInformation(ptr::null_mut(), 0, &mut needed, GetCurrentProcess(), 0);
        }
        if needed == 0 {
            return None;
        }
        let mut buf = vec![0u8; needed as usize];
        let mut returned: u32 = 0;
        let ok = unsafe {
            GetSystemCpuSetInformation(
                buf.as_mut_ptr(),
                needed,
                &mut returned,
                GetCurrentProcess(),
                0,
            )
        };
        if ok == 0 || returned == 0 {
            return None;
        }
        buf.truncate(returned as usize);
        Some(buf)
    }

    pub fn pin_current_thread(cpus: &[u32]) -> bool {
        let ok = unsafe {
            SetThreadSelectedCpuSets(GetCurrentThread(), cpus.as_ptr(), cpus.len() as u32)
        };
        ok != 0
    }
}

// ─────────────────────────────── Linux ───────────────────────────────────────

#[cfg(target_os = "linux")]
mod imp {
    //! Two hybrid signals: `cpu/types/` (Intel core vs atom) and
    //! `cpu_capacity` (Arm, some Intel kernels). Type rank dominates,
    //! capacity breaks ties within a type.

    use super::RawCore;
    use std::collections::{BTreeMap, HashMap};
    use std::fs;
    use std::path::Path;

    const CPU_ROOT: &str = "/sys/devices/system/cpu";

    pub fn detect() -> Option<Vec<RawCore>> {
        let root = Path::new(CPU_ROOT);
        let present = parse_cpu_list(&fs::read_to_string(root.join("present")).ok()?);
        if present.is_empty() {
            return None;
        }
        let type_rank = read_type_ranks(root);

        // Group logical CPUs into cores by their SMT sibling list.
        let mut cores: BTreeMap<Vec<u32>, u32> = BTreeMap::new();
        for cpu in &present {
            let dir = root.join(format!("cpu{cpu}"));
            let mut siblings = ["thread_siblings_list", "core_cpus_list"]
                .iter()
                .find_map(|f| fs::read_to_string(dir.join("topology").join(f)).ok())
                .map(|s| parse_cpu_list(&s))
                .unwrap_or_default();
            if siblings.is_empty() {
                siblings = vec![*cpu];
            }
            let capacity = read_u32(&dir.join("cpu_capacity")).unwrap_or(0);
            let class = type_rank.get(cpu).copied().unwrap_or(0) * 1_000_000 + capacity;
            let slot = cores.entry(siblings).or_insert(0);
            *slot = (*slot).max(class);
        }

        Some(
            cores
                .into_iter()
                .map(|(cpus, class)| RawCore {
                    class,
                    threads: cpus.len(),
                    cpus,
                })
                .collect(),
        )
    }

    /// `cpu/types/<name>/cpulist` -> coarse rank per logical CPU.
    fn read_type_ranks(root: &Path) -> HashMap<u32, u32> {
        let mut ranks: HashMap<u32, u32> = HashMap::new();
        let Ok(entries) = fs::read_dir(root.join("types")) else {
            return ranks;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            let rank = if name.contains("core") {
                2
            } else if name.contains("atom") {
                1
            } else {
                continue;
            };
            let Ok(list) = fs::read_to_string(entry.path().join("cpulist")) else {
                continue;
            };
            for cpu in parse_cpu_list(&list) {
                let slot = ranks.entry(cpu).or_insert(0);
                *slot = (*slot).max(rank);
            }
        }
        ranks
    }

    fn read_u32(path: &Path) -> Option<u32> {
        fs::read_to_string(path).ok()?.trim().parse().ok()
    }

    /// Parse a sysfs CPU list: `0-7`, `0,2-4`, `3`.
    fn parse_cpu_list(text: &str) -> Vec<u32> {
        let mut out = Vec::new();
        for part in text.trim().split(',').filter(|p| !p.is_empty()) {
            match part.split_once('-') {
                Some((lo, hi)) => {
                    if let (Ok(lo), Ok(hi)) = (lo.trim().parse::<u32>(), hi.trim().parse::<u32>()) {
                        out.extend(lo..=hi);
                    }
                }
                None => {
                    if let Ok(cpu) = part.trim().parse::<u32>() {
                        out.push(cpu);
                    }
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    unsafe extern "C" {
        /// pid 0 is the calling task, i.e. this thread.
        fn sched_setaffinity(pid: i32, cpusetsize: usize, mask: *const u8) -> i32;
    }

    pub fn pin_current_thread(cpus: &[u32]) -> bool {
        let Some(&max) = cpus.iter().max() else {
            return false;
        };
        // The kernel rejects a size that is not a multiple of the word.
        let bytes = ((max as usize / 8) + 1).div_ceil(8) * 8;
        let mut mask = vec![0u8; bytes];
        for &cpu in cpus {
            mask[cpu as usize / 8] |= 1 << (cpu % 8);
        }
        unsafe { sched_setaffinity(0, mask.len(), mask.as_ptr()) == 0 }
    }
}

// ─────────────────────────────── macOS ───────────────────────────────────────

#[cfg(target_os = "macos")]
mod imp {
    //! Darwin exposes perf levels, not per-core topology; level 0 is fastest.
    //! It has no usable thread-affinity API, so the plan sizes only.

    use super::RawCore;
    use std::ffi::{c_char, c_void, CString};

    unsafe extern "C" {
        fn sysctlbyname(
            name: *const c_char,
            oldp: *mut c_void,
            oldlenp: *mut usize,
            newp: *const c_void,
            newlen: usize,
        ) -> i32;
    }

    pub fn detect() -> Option<Vec<RawCore>> {
        let levels = sysctl_int("hw.nperflevels")?;
        if levels <= 0 {
            return None;
        }
        let mut cores = Vec::new();
        for level in 0..levels {
            let physical = sysctl_int(&format!("hw.perflevel{level}.physicalcpu")).unwrap_or(0);
            if physical <= 0 {
                continue;
            }
            let logical =
                sysctl_int(&format!("hw.perflevel{level}.logicalcpu")).unwrap_or(physical);
            // Invert so bigger is faster.
            let class = (levels - 1 - level) as u32;
            let threads = (logical.max(physical) as usize).div_ceil(physical as usize);
            for _ in 0..physical {
                cores.push(RawCore {
                    class,
                    threads,
                    cpus: Vec::new(),
                });
            }
        }
        (!cores.is_empty()).then_some(cores)
    }

    /// Darwin types these as `int` or `int64_t` per node; accept either.
    fn sysctl_int(name: &str) -> Option<i64> {
        let cname = CString::new(name).ok()?;
        let mut buf = [0u8; 8];
        let mut len = buf.len();
        let rc = unsafe {
            sysctlbyname(
                cname.as_ptr(),
                buf.as_mut_ptr().cast(),
                &mut len,
                std::ptr::null(),
                0,
            )
        };
        if rc != 0 {
            return None;
        }
        match len {
            4 => Some(i64::from(i32::from_ne_bytes(buf[..4].try_into().ok()?))),
            8 => Some(i64::from_ne_bytes(buf)),
            _ => None,
        }
    }

    pub fn pin_current_thread(_cpus: &[u32]) -> bool {
        false
    }
}

// ─────────────────────────── everything else ─────────────────────────────────

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod imp {
    use super::RawCore;

    pub fn detect() -> Option<Vec<RawCore>> {
        None
    }

    pub fn pin_current_thread(_cpus: &[u32]) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `(class, cores, threads per core)`
    fn topo(spec: &[(u32, usize, usize)]) -> Topology {
        classify(
            spec.iter()
                .flat_map(|&(class, count, threads)| {
                    (0..count).map(move |_| RawCore {
                        class,
                        threads,
                        cpus: Vec::new(),
                    })
                })
                .collect(),
        )
    }

    #[test]
    fn homogeneous_cpu_yields_no_plan() {
        let t = topo(&[(0, 8, 2)]);
        assert_eq!(t.count(CoreKind::Performance), 8);
        assert!(t.plan().is_none());
    }

    #[test]
    fn two_tiers_spare_one_efficiency_core() {
        // 6 P with SMT + 8 E -> 12 + 7.
        let t = topo(&[(1, 6, 2), (0, 8, 1)]);
        assert_eq!(t.count(CoreKind::LowPower), 0);
        assert_eq!(t.plan().expect("hybrid").threads, 19);
    }

    #[test]
    fn three_tiers_spare_one_e_core_and_all_lp_e() {
        // 6 P with SMT + 8 E + 2 LP-E -> 12 + 7.
        let t = topo(&[(2, 6, 2), (1, 8, 1), (0, 2, 1)]);
        assert_eq!(t.count(CoreKind::Performance), 6);
        assert_eq!(t.count(CoreKind::Efficiency), 8);
        assert_eq!(t.count(CoreKind::LowPower), 2);
        assert_eq!(t.plan().expect("hybrid").threads, 19);
    }

    #[test]
    fn a_lone_efficiency_core_is_the_one_left_free() {
        let t = topo(&[(1, 4, 1), (0, 1, 1)]);
        assert_eq!(t.plan().expect("hybrid").threads, 4);
    }

    #[test]
    fn affinity_ids_come_only_from_selected_cores() {
        let cores = vec![
            RawCore {
                class: 1,
                threads: 2,
                cpus: vec![0, 1],
            },
            RawCore {
                class: 0,
                threads: 1,
                cpus: vec![2],
            },
            RawCore {
                class: 0,
                threads: 1,
                cpus: vec![3],
            },
        ];
        let plan = classify(cores).plan().expect("hybrid");
        assert_eq!(plan.threads, 3);
        assert_eq!(plan.cpus, vec![0, 1, 2]);
    }

    /// Detection must not panic here, and a plan never exceeds the machine.
    #[test]
    fn detection_is_self_consistent() {
        let Some(t) = Topology::detect() else {
            println!("SKIPPED: no topology source on this platform");
            return;
        };
        assert!(!t.cores.is_empty());
        let total: usize = t.cores.iter().map(|c| c.threads).sum();
        if let Some(plan) = t.plan() {
            assert!(plan.threads > 0 && plan.threads <= total);
            println!("{}", plan.summary);
        }
    }
}
