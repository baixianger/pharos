//! One requested interval, no persistent collector or process enumeration.
//! CPU ticks cover user/system/nice/idle across every logical processor.

#[derive(Debug)]
pub(crate) struct CpuSample {
    pub percent: f64,
    pub window_ms: u64,
}

#[cfg(any(target_os = "macos", test))]
fn utilization(before: &[[u32; 4]], after: &[[u32; 4]]) -> Option<f64> {
    if before.is_empty() || before.len() != after.len() {
        return None;
    }
    let mut total = 0_u64;
    let mut busy = 0_u64;
    for (first, last) in before.iter().zip(after) {
        // Natural-width counters can wrap while the backend stays alive.
        for state in 0..4 {
            let delta = u64::from(last[state].wrapping_sub(first[state]));
            total += delta;
            if state != 2 {
                // CPU_STATE_IDLE in mach/machine.h
                busy += delta;
            }
        }
    }
    (total > 0).then(|| ((busy as f64 / total as f64) * 1000.0).round() / 10.0)
}

#[cfg(target_os = "macos")]
mod macos {
    use super::{CpuSample, utilization};
    use std::time::{Duration, Instant};

    use mach2::{
        kern_return::{KERN_SUCCESS, kern_return_t},
        mach_init::mach_host_self,
        mach_port::mach_port_deallocate,
        message::mach_msg_type_number_t,
        port::mach_port_t,
        traps::mach_task_self,
        vm::mach_vm_deallocate,
        vm_types::{integer_t, natural_t},
    };

    // mach2 supplies right/VM ownership but omits this CPU query. Match the
    // SDK's mach/mach_host.h declaration and processor_info.h flavor/layout.
    unsafe extern "C" {
        fn host_processor_info(
            host: mach_port_t,
            flavor: i32,
            processors: *mut natural_t,
            info: *mut *mut integer_t,
            count: *mut mach_msg_type_number_t,
        ) -> kern_return_t;
    }
    const PROCESSOR_CPU_LOAD_INFO: i32 = 2;

    struct HostPort(mach_port_t);
    impl Drop for HostPort {
        fn drop(&mut self) {
            // SAFETY: this is the send right acquired by mach_host_self below.
            unsafe {
                mach_port_deallocate(mach_task_self(), self.0);
            }
        }
    }

    struct ProcessorInfo {
        data: *mut integer_t,
        count: mach_msg_type_number_t,
    }
    impl Drop for ProcessorInfo {
        fn drop(&mut self) {
            if !self.data.is_null() && self.count != 0 {
                // SAFETY: host_processor_info returns this out-of-line array
                // in our VM, with count integer_t elements. It is copied before
                // this owner is dropped; it never escapes as a borrowed slice.
                unsafe {
                    mach_vm_deallocate(
                        mach_task_self(),
                        self.data as u64,
                        u64::from(self.count) * std::mem::size_of::<integer_t>() as u64,
                    );
                }
            }
        }
    }

    fn ticks() -> Option<Vec<[u32; 4]>> {
        // SAFETY: mach_host_self requires no input and returns a host send right.
        let host = HostPort(unsafe { mach_host_self() });
        if host.0 == 0 {
            return None;
        }
        let mut processors = 0;
        let mut info = ProcessorInfo {
            data: std::ptr::null_mut(),
            count: 0,
        };
        // SAFETY: all out-pointers are writable for the documented ABI types.
        // PROCESSOR_CPU_LOAD_INFO returns four natural-width counters per CPU.
        let result = unsafe {
            host_processor_info(
                host.0,
                PROCESSOR_CPU_LOAD_INFO,
                &mut processors,
                &mut info.data,
                &mut info.count,
            )
        };
        if result != KERN_SUCCESS
            || info.data.is_null()
            || processors == 0
            || processors > 4096
            || info.count != processors.checked_mul(4)?
        {
            return None;
        }
        // SAFETY: the successful Mach response defines count initialized
        // integer_t elements. The validated layout is copied before deallocation.
        let counters = unsafe { std::slice::from_raw_parts(info.data, info.count as usize) };
        Some(
            counters
                .as_chunks::<4>()
                .0
                .iter()
                .map(|cpu| cpu.map(|counter| counter as u32))
                .collect(),
        )
    }

    pub(super) fn sample() -> Option<CpuSample> {
        let first = ticks()?;
        let start = Instant::now();
        std::thread::sleep(Duration::from_millis(250));
        let last = ticks()?;
        let window_ms = u64::try_from(start.elapsed().as_millis()).ok()?;
        if !(1..=60_000).contains(&window_ms) {
            return None;
        }
        Some(CpuSample {
            percent: utilization(&first, &last)?,
            window_ms,
        })
    }
}

pub(crate) fn sample() -> Option<CpuSample> {
    #[cfg(target_os = "macos")]
    {
        macos::sample()
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::utilization;

    #[test]
    fn interval_counts_busy_and_idle_ticks_across_every_processor() {
        // Prior lifetime totals do not enter this interval. One fully busy CPU
        // plus three idle CPUs is25%, already normalized over the whole host.
        let before = [[900_000, 500_000, 400_000, 30_000]; 4];
        let mut after = before;
        after[0][0] += 10;
        after[0][1] += 10;
        after[0][3] += 5;
        for cpu in &mut after[1..] {
            cpu[2] += 25;
        }
        assert_eq!(utilization(&before, &after), Some(25.0));
        assert_eq!(utilization(&[[0; 4]], &[[0, 0, 25, 0]]), Some(0.0));
        assert_eq!(utilization(&[[0; 4]], &[[10, 10, 0, 5]]), Some(100.0));
    }

    #[test]
    fn wrapped_counters_work_but_missing_intervals_and_topology_changes_are_unknown() {
        assert_eq!(
            utilization(&[[u32::MAX - 4, 0, 10, 0]], &[[5, 0, 20, 0]]),
            Some(50.0)
        );
        assert_eq!(utilization(&[[1; 4]], &[[1; 4]]), None);
        assert_eq!(utilization(&[], &[]), None);
        assert_eq!(utilization(&[[0; 4]], &[[1; 4]; 2]), None);
    }
}
