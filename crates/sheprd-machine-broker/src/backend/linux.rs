//! Linux QEMU/KVM runtime adapter backed by `sheprd-machine-host`.

use crate::{Error, Result};
use sheprd_machine_broker_client::protocol::MachineState;
use sheprd_machine_host::{
    Name,
    backend::kvm::{
        HostCapabilities, args,
        process::{QemuProcess, prepare_runtime},
        qmp::QmpClient,
    },
    configuration, store,
};
use sheprd_machine_protocol::{self as wire, Request as AgentRequest};
use std::{
    collections::HashMap,
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

const AGENT_SLACK: Duration = Duration::from_secs(20);

struct RunningQemu {
    process: QemuProcess,
    qmp: QmpClient,
    agent_sock: PathBuf,
}

pub(super) struct LinuxRuntime {
    running: Arc<Mutex<HashMap<String, RunningQemu>>>,
}

impl LinuxRuntime {
    pub(super) fn new() -> Self {
        Self {
            running: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub(super) fn states(&self) -> HashMap<String, MachineState> {
        let mut guard = self
            .running
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.retain(|_, vm| vm.process.is_running());
        guard
            .keys()
            .map(|name| (name.clone(), MachineState::Running))
            .collect()
    }

    pub(super) fn live_count(&self) -> u32 {
        u32::try_from(self.states().len()).unwrap_or(u32::MAX)
    }

    pub(super) fn start(&self, name: &Name) -> Result<MachineState> {
        if self.states().contains_key(name.as_str()) {
            return Ok(MachineState::Running);
        }
        let folder = store::folder(name)?;
        let bundle = configuration::Bundle::read(name)?;
        let host = HostCapabilities::probe();
        let runtime = prepare_runtime(name, &folder)?;
        let custom = sheprd_machine_host::backend::kvm::custom::read_in(&folder).ok();
        let spec = args::build(&folder, &bundle, &host, &runtime, custom.as_ref())?;
        let process = QemuProcess::spawn(&spec, host.swtpm.as_deref(), &runtime)?;
        let running = Arc::clone(&self.running);
        let machine_name = name.as_str().to_owned();
        let qmp = QmpClient::connect(runtime.qmp_sock.clone(), move |_| {
            running
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&machine_name);
        })?;
        self.running
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                name.as_str().to_owned(),
                RunningQemu {
                    process,
                    qmp,
                    agent_sock: runtime.agent_sock,
                },
            );
        Ok(MachineState::Running)
    }

    pub(super) fn suspend(&self, name: &Name) -> Result<MachineState> {
        Err(Error::Unsupported(format!(
            "suspend is not supported on Linux KVM for {}",
            name.as_str()
        )))
    }

    pub(super) fn stop(&self, name: &Name, force: bool) -> Result<MachineState> {
        let vm = self
            .running
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(name.as_str());
        let Some(vm) = vm else {
            return Ok(MachineState::Stopped);
        };
        if force {
            let _ = vm.qmp.quit();
            vm.process.kill();
        } else if vm.qmp.system_powerdown().is_err() {
            vm.process.kill();
        }
        Ok(MachineState::Stopped)
    }

    pub(super) fn agent_request(
        &self,
        name: &Name,
        request: &AgentRequest,
    ) -> Result<serde_json::Value> {
        let agent_sock = self
            .running
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(name.as_str())
            .map(|vm| vm.agent_sock.clone())
            .ok_or_else(|| Error::MachineNotRunning(name.as_str().to_owned()))?;
        let stream = UnixStream::connect(&agent_sock).map_err(|error| Error::AgentUnreachable {
            machine: name.as_str().to_owned(),
            reason: error.to_string(),
        })?;
        let extra = match request {
            AgentRequest::Exec { timeout_ms, .. } => Duration::from_millis(*timeout_ms),
            other => other.posting_time(),
        };
        stream.set_read_timeout(Some(extra + AGENT_SLACK))?;
        stream.set_write_timeout(Some(AGENT_SLACK))?;
        let bytes = wire::exchange(&stream, request).map_err(|error| Error::AgentUnreachable {
            machine: name.as_str().to_owned(),
            reason: error.to_string(),
        })?;
        serde_json::from_slice(&bytes).map_err(|error| Error::AgentRefused {
            message: format!("invalid agent JSON reply: {error}"),
        })
    }
}
