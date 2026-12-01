//! One Embassy spin executor and one permanently allocated initial task.
use crate::board::probe::{BootResources, run};
use core::{future::Future, mem::MaybeUninit};
use embassy_executor::{Executor, Spawner, raw::TaskStorage};

struct Arm7;
critical_section::set_impl!(Arm7);

unsafe impl critical_section::Impl for Arm7 {
    unsafe fn acquire() -> u32 {
        unsafe extern "C" {
            fn arm7_mask_interrupts() -> u32;
        }
        unsafe { arm7_mask_interrupts() }
    }
    unsafe fn release(saved: u32) {
        unsafe extern "C" {
            fn arm7_restore_interrupts(saved: u32);
        }
        unsafe { arm7_restore_interrupts(saved) }
    }
}

// The async function's future is anonymous. Size its storage from the actual
// function (including Embassy's task header), not an arbitrary task arena.
const fn task_words<F: Future + 'static>(_: fn(BootResources) -> F) -> usize {
    size_of::<TaskStorage<F>>().div_ceil(size_of::<u64>())
}

const ROOT_WORDS: usize = task_words(run);
#[repr(transparent)]
struct InitialTask([MaybeUninit<u64>; ROOT_WORDS]);

impl InitialTask {
    fn spawn<F: Future + 'static>(&'static mut self, spawner: Spawner, future: impl FnOnce() -> F) {
        const {
            assert!(size_of::<TaskStorage<F>>() <= size_of::<Self>());
            assert!(align_of::<TaskStorage<F>>() <= align_of::<Self>());
        }
        // The exclusive static borrow is consumed here. Every byte of this
        // suitably aligned slot is uninitialized storage until the write.
        let slot = unsafe { &mut *self.0.as_mut_ptr().cast::<MaybeUninit<TaskStorage<F>>>() };
        let task = slot.write(TaskStorage::new());
        match task.spawn(future) {
            Ok(token) => spawner.spawn(token),
            // A freshly initialized, unpublished slot cannot already be busy.
            // Refuse to link if the optimizer cannot prove that for this target.
            Err(embassy_executor::SpawnError::Busy) => {
                unsafe extern "C" {
                    fn ERROR_initial_task_was_not_proven_fresh() -> !;
                }
                unsafe { ERROR_initial_task_was_not_proven_fresh() }
            }
        }
    }
}

pub(super) struct BootExecutor {
    executor: MaybeUninit<Executor>,
    task: InitialTask,
}

impl BootExecutor {
    pub(super) const EMPTY: Self = Self {
        executor: MaybeUninit::uninit(),
        task: InitialTask([MaybeUninit::uninit(); _]),
    };

    pub(super) fn start(&'static mut self, resources: BootResources) -> ! {
        let Self { executor, task } = self;
        executor.write(Executor::new()).run(move |spawner| {
            task.spawn(spawner, move || run(resources));
        })
    }
}
