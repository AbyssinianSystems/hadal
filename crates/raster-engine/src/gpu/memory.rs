// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Buffers that are used again: making one costs more than most kernels.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Use {
    /// What kernels read and write.
    Storage,
    Params,
    /// Copied to, then read by the CPU.
    Back,
}

/// Unused buffers past this many bytes are freed.
const IDLE_BYTES: u64 = 512 << 20;

pub struct Pool {
    device: wgpu::Device,
    idle: Mutex<Idle>,
}

#[derive(Default)]
struct Idle {
    buffers: HashMap<(Use, u64), Vec<wgpu::Buffer>>,
    bytes: u64,
}

/// At least `bytes` long, with anything in it. Goes back to the pool when dropped, so whatever has it
/// in work not yet sent to the GPU must hold on to it.
pub struct Buffer {
    pub wgpu: wgpu::Buffer,
    /// How much of it is meant.
    pub bytes: u64,
    usage: Use,
    pool: Arc<Pool>,
}

impl Pool {
    pub fn new(device: wgpu::Device) -> Pool {
        Pool { device, idle: Mutex::default() }
    }

    fn lock(&self) -> MutexGuard<'_, Idle> {
        // Nothing in here panics halfway through a change.
        self.idle.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn get(self: &Arc<Pool>, usage: Use, bytes: u64) -> Buffer {
        // Few sizes, so that one that was used before fits.
        let size = bytes.max(256).next_power_of_two();
        let idle = {
            let mut idle = self.lock();
            let found = idle.buffers.get_mut(&(usage, size)).and_then(Vec::pop);
            idle.bytes -= found.as_ref().map_or(0, |_| size);
            found
        };
        let wgpu = idle.unwrap_or_else(|| {
            use wgpu::BufferUsages as U;
            self.device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size,
                usage: match usage {
                    Use::Storage => U::STORAGE | U::COPY_SRC | U::COPY_DST,
                    Use::Params => U::UNIFORM | U::COPY_DST,
                    Use::Back => U::MAP_READ | U::COPY_DST,
                },
                mapped_at_creation: false,
            })
        });
        Buffer { wgpu, bytes, usage, pool: self.clone() }
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        let (size, mut idle) = (self.wgpu.size(), self.pool.lock());
        if idle.bytes + size <= IDLE_BYTES {
            idle.bytes += size;
            idle.buffers.entry((self.usage, size)).or_default().push(self.wgpu.clone());
        }
    }
}
