//! Bounded execution of one guest call.
//!
//! Each call gets a fresh instance, so a guest keeps no state between calls.
//! The only import is `slopssh.notify`.

use std::sync::mpsc;
use std::time::Duration;

use serde::Deserialize;
use wasmtime::{
    Caller, Config, Engine, ExternType, FuncType, Linker, Module, Store, StoreLimits,
    StoreLimitsBuilder, Trap, ValType,
};

use super::manifest::{Manifest, Permission};

const IMPORT_MODULE: &str = "slopssh";
const DENIED: i32 = -1;
const RATE_LIMITED: i32 = -2;
const INVALID: i32 = -3;

/// Resource limits applied to guests.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Largest linear memory.
    pub memory_bytes: usize,
    /// Instruction budget for one call.
    pub fuel: u64,
    /// Wall-clock budget for one call.
    pub deadline: Duration,
    /// Largest payload a guest may hand to the host.
    pub payload_bytes: usize,
    /// Host calls allowed during one guest call.
    pub host_calls: u32,
    /// Notifications one plugin may post per minute.
    pub notifications_per_minute: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            memory_bytes: 16 * 1024 * 1024,
            fuel: 50_000_000,
            deadline: Duration::from_millis(500),
            payload_bytes: 1024,
            host_calls: 32,
            notifications_per_minute: 10,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Note {
    pub title: String,
    pub body: String,
}

pub(crate) struct Outcome {
    /// The handler's return value. Zero means success.
    pub status: i32,
    pub notes: Vec<Note>,
}

struct HostState {
    store_limits: StoreLimits,
    limits: Limits,
    permissions: Vec<Permission>,
    budget: usize,
    host_calls: u32,
    notes: Vec<Note>,
}

pub(crate) struct Sandbox {
    engine: Engine,
    linker: Linker<HostState>,
    pub limits: Limits,
}

impl Sandbox {
    pub fn new(limits: Limits) -> Result<Self, String> {
        let mut config = Config::new();
        config.consume_fuel(true);
        config.epoch_interruption(true);
        let engine = Engine::new(&config).map_err(|e| e.to_string())?;
        let mut linker = Linker::new(&engine);
        linker
            .func_wrap(IMPORT_MODULE, "notify", notify)
            .map_err(|e| e.to_string())?;
        Ok(Self {
            engine,
            linker,
            limits,
        })
    }

    /// Compiles a module and checks it against ABI 1 before anything runs.
    pub fn compile(&self, bytes: &[u8], manifest: &Manifest) -> Result<Module, String> {
        let module = Module::from_binary(&self.engine, bytes)
            .map_err(|error| format!("invalid Wasm module: {}", short(&error.to_string())))?;

        for import in module.imports() {
            let supported = import.module() == IMPORT_MODULE
                && import.name() == "notify"
                && import.ty().func().is_some_and(|ty| signature(ty, 2, 1));
            if !supported {
                return Err(format!(
                    "incompatible ABI: unsupported import {}.{}",
                    short(import.module()),
                    short(import.name())
                ));
            }
        }

        if !matches!(module.get_export("memory"), Some(ExternType::Memory(_))) {
            return Err("incompatible ABI: export 'memory' is missing".into());
        }
        let mut functions = vec![("alloc", 1, 1), ("dealloc", 2, 0)];
        if !manifest.events.is_empty() {
            functions.push(("on_event", 2, 1));
        }
        if !manifest.commands.is_empty() {
            functions.push(("run_command", 2, 1));
        }
        for (name, params, results) in functions {
            let matches = module
                .get_export(name)
                .and_then(|ty| ty.func().map(|ty| signature(ty, params, results)));
            if matches != Some(true) {
                return Err(format!(
                    "incompatible ABI: export '{name}' is missing or has the wrong signature"
                ));
            }
        }
        Ok(module)
    }

    /// Calls `export` with `input` copied into guest memory. Any error means the
    /// guest trapped or broke the ABI, and nothing it queued is delivered.
    pub fn call(
        &self,
        module: &Module,
        export: &str,
        input: &[u8],
        permissions: &[Permission],
        budget: usize,
    ) -> Result<Outcome, String> {
        let state = HostState {
            store_limits: StoreLimitsBuilder::new()
                .memory_size(self.limits.memory_bytes)
                .table_elements(10_000)
                .instances(1)
                .memories(1)
                .tables(2)
                .trap_on_grow_failure(true)
                .build(),
            limits: self.limits,
            permissions: permissions.to_vec(),
            budget,
            host_calls: 0,
            notes: Vec::new(),
        };
        let mut store = Store::new(&self.engine, state);
        store.limiter(|state| &mut state.store_limits);
        store
            .set_fuel(self.limits.fuel)
            .map_err(|e| e.to_string())?;
        store.set_epoch_deadline(1);

        // Guests run one at a time on the plugin thread, so advancing the epoch
        // only interrupts this call.
        let (finished, watch) = mpsc::channel::<()>();
        let engine = self.engine.clone();
        let deadline = self.limits.deadline;
        let watchdog = std::thread::Builder::new()
            .name("slopssh-plugin-watchdog".into())
            .spawn(move || {
                if watch.recv_timeout(deadline) == Err(mpsc::RecvTimeoutError::Timeout) {
                    engine.increment_epoch();
                }
            })
            .map_err(|e| e.to_string())?;

        let result = self.run(&mut store, module, export, input);
        drop(finished);
        let _ = watchdog.join();

        let status = result.map_err(|error| describe(&error))?;
        Ok(Outcome {
            status,
            notes: std::mem::take(&mut store.data_mut().notes),
        })
    }

    fn run(
        &self,
        store: &mut Store<HostState>,
        module: &Module,
        export: &str,
        input: &[u8],
    ) -> wasmtime::Result<i32> {
        let instance = self.linker.instantiate(&mut *store, module)?;
        let memory = instance
            .get_memory(&mut *store, "memory")
            .ok_or_else(|| wasmtime::Error::msg("export 'memory' is missing"))?;
        let alloc = instance.get_typed_func::<u32, u32>(&mut *store, "alloc")?;
        let dealloc = instance.get_typed_func::<(u32, u32), ()>(&mut *store, "dealloc")?;
        let handler = instance.get_typed_func::<(u32, u32), i32>(&mut *store, export)?;

        // The host owns this buffer: it allocates, lends it to the handler and
        // frees it.
        let length = u32::try_from(input.len())?;
        let pointer = alloc.call(&mut *store, length)?;
        if pointer == 0 {
            return Err(wasmtime::Error::msg("alloc returned a null pointer"));
        }
        memory
            .write(&mut *store, pointer as usize, input)
            .map_err(|_| wasmtime::Error::msg("alloc returned memory out of bounds"))?;
        let status = handler.call(&mut *store, (pointer, length))?;
        dealloc.call(&mut *store, (pointer, length))?;
        Ok(status)
    }
}

/// `slopssh.notify(ptr, len) -> i32`. The guest keeps ownership of the buffer;
/// the host copies it during the call.
fn notify(mut caller: Caller<'_, HostState>, pointer: u32, length: u32) -> wasmtime::Result<i32> {
    let state = caller.data_mut();
    state.host_calls += 1;
    if state.host_calls > state.limits.host_calls {
        return Err(wasmtime::Error::msg("too many host calls"));
    }
    if !state.permissions.contains(&Permission::Notifications) {
        return Ok(DENIED);
    }
    if length as usize > state.limits.payload_bytes {
        return Err(wasmtime::Error::msg("output larger than the host accepts"));
    }
    if state.notes.len() >= state.budget {
        return Ok(RATE_LIMITED);
    }

    let memory = caller
        .get_export("memory")
        .and_then(|export| export.into_memory())
        .ok_or_else(|| wasmtime::Error::msg("export 'memory' is missing"))?;
    let start = pointer as usize;
    let bytes = start
        .checked_add(length as usize)
        .and_then(|end| memory.data(&caller).get(start..end))
        .ok_or_else(|| wasmtime::Error::msg("notify pointer out of bounds"))?;
    let Ok(note) = serde_json::from_slice::<Note>(bytes) else {
        return Ok(INVALID);
    };
    let clean = |text: &str| -> String { text.chars().filter(|c| !c.is_control()).collect() };
    let note = Note {
        title: clean(&note.title),
        body: clean(&note.body),
    };
    if note.title.trim().is_empty()
        || note.title.chars().count() > 80
        || note.body.chars().count() > 400
    {
        return Ok(INVALID);
    }
    caller.data_mut().notes.push(note);
    Ok(0)
}

fn signature(ty: &FuncType, params: usize, results: usize) -> bool {
    ty.params().len() == params
        && ty.results().len() == results
        && ty.params().all(|p| matches!(p, ValType::I32))
        && ty.results().all(|r| matches!(r, ValType::I32))
}

/// Guest-controlled text shown in the UI is bounded and stripped.
fn short(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(200).collect()
}

fn describe(error: &wasmtime::Error) -> String {
    match error.downcast_ref::<Trap>() {
        Some(Trap::OutOfFuel) => "used up its instruction budget".into(),
        Some(Trap::Interrupt) => "exceeded its time limit".into(),
        Some(trap) => format!("trapped: {trap}"),
        None => short(&error.root_cause().to_string()),
    }
}
