//! Interactive agent authentication flow wired into [`Session`].

use sheprd_chat_protocol::{AuthPrompt, AuthState, Change, NoticeLevel, Rejection};

use crate::agent_auth::{self, AuthEvent, AuthRunner};

use super::{Flow, Session, Update};

impl<R: FnMut(Update)> Session<R> {
    pub(super) fn auth_poll_deadline(&self) -> Option<std::time::Instant> {
        self.auth_runner
            .as_ref()
            .map(|_| std::time::Instant::now() + std::time::Duration::from_millis(200))
    }

    /// Takes a pending agent relaunch queued during [`Self::tick`].
    pub(crate) fn take_launch(&mut self) -> Option<Flow> {
        if self.idle.retiring.is_some() {
            return None;
        }
        self.launch.take().map(|agent| Flow::Launch {
            agent,
            harness: self.harness,
            load: self.config.load.clone(),
        })
    }

    /// Emits an interactive [`AuthPrompt`] so attached phones and desktops can
    /// sign in to this chat's agent directly through ACP.
    pub(super) fn offer_agent_auth(&mut self, message: String) {
        let Some(agent) = self.config.harness else {
            return;
        };
        let prompt = agent_auth::prompt_for(agent, message);
        self.set_auth_prompt(Some(prompt));
    }

    pub(super) fn set_auth_prompt(&mut self, auth: Option<AuthPrompt>) {
        if self.transcript.auth == auth {
            return;
        }
        self.emit(Change::Auth { auth });
    }

    pub(super) fn start_auth(&mut self, method_id: String) -> Result<(), Rejection> {
        let Some(agent) = self.config.harness else {
            return Err(Rejection::Unsupported);
        };
        let methods = agent_auth::methods_for(agent);
        let Some(chosen) = methods.iter().find(|m| m.id == method_id) else {
            return Err(Rejection::Unsupported);
        };
        if let Some(mut old) = self.auth_runner.take() {
            old.stop();
        }
        if method_id == "api_key" {
            self.auth_runner = Some(AuthRunner::api_key(agent));
            let prompt = AuthPrompt {
                agent: agent.name().to_owned(),
                agent_name: agent.display_name().to_owned(),
                methods,
                state: AuthState::InProgress {
                    method_id,
                    url: None,
                    user_code: None,
                    instructions: format!(
                        "Paste your API key for {}. It will be stored securely on this server.",
                        agent.display_name()
                    ),
                    expects_code: true,
                    code_label: Some("API key".to_owned()),
                },
            };
            self.set_auth_prompt(Some(prompt));
            return Ok(());
        }

        let search = crate::agents::search_path(
            std::env::var_os("PATH").as_deref(),
            std::env::home_dir().as_deref(),
        );
        match AuthRunner::spawn_cli(agent, &method_id, &self.config.cwd, Some(&search)) {
            Ok(runner) => {
                self.auth_runner = Some(runner);
                let prompt = AuthPrompt {
                    agent: agent.name().to_owned(),
                    agent_name: agent.display_name().to_owned(),
                    methods: methods.clone(),
                    state: AuthState::InProgress {
                        method_id,
                        url: None,
                        user_code: None,
                        instructions: format!("Starting {} sign-in…", chosen.name),
                        expects_code: false,
                        code_label: Some("Authorization code".to_owned()),
                    },
                };
                self.set_auth_prompt(Some(prompt));
                Ok(())
            }
            Err(error) => {
                let prompt = AuthPrompt {
                    agent: agent.name().to_owned(),
                    agent_name: agent.display_name().to_owned(),
                    methods,
                    state: AuthState::Failed {
                        message: error.to_string(),
                    },
                };
                self.set_auth_prompt(Some(prompt));
                Ok(())
            }
        }
    }

    pub(super) fn submit_auth_code(&mut self, value: String) -> Result<(), Rejection> {
        let Some(runner) = self.auth_runner.as_ref() else {
            return Err(Rejection::NotReady);
        };
        let agent = runner.agent;
        if runner.method_id == "api_key" {
            match agent_auth::save_api_key(agent, &value) {
                Ok(var_name) => {
                    self.apply_saved_api_key_method(agent, &var_name);
                    self.auth_runner = None;
                    self.set_auth_prompt(None);
                    let notice = self.projector.notice(
                        NoticeLevel::Info,
                        format!(
                            "Saved {var_name} for {}. Reconnecting…",
                            agent.display_name()
                        ),
                    );
                    self.emit(notice);
                    self.restart_after_auth();
                }
                Err(error) => {
                    self.set_auth_prompt(Some(AuthPrompt {
                        agent: agent.name().to_owned(),
                        agent_name: agent.display_name().to_owned(),
                        methods: agent_auth::methods_for(agent),
                        state: AuthState::Failed {
                            message: error.to_string(),
                        },
                    }));
                }
            }
            return Ok(());
        }
        if let Err(error) = runner.send_input(value.trim()) {
            self.set_auth_prompt(Some(AuthPrompt {
                agent: agent.name().to_owned(),
                agent_name: agent.display_name().to_owned(),
                methods: agent_auth::methods_for(agent),
                state: AuthState::Failed {
                    message: error.to_string(),
                },
            }));
        }
        Ok(())
    }

    pub(crate) fn apply_saved_api_key_method(
        &mut self,
        agent: crate::agents::Agent,
        var_name: &str,
    ) {
        if var_name == "GEMINI_API_KEY" {
            match agent {
                crate::agents::Agent::Gemini => {
                    self.config.gemini_auth_method = Some("gemini-api-key".to_owned());
                }
                crate::agents::Agent::Antigravity => {
                    self.config.antigravity_auth_method = Some("gemini-api-key".to_owned());
                }
                _ => {}
            }
        }
    }

    pub(super) fn cancel_auth(&mut self) -> Result<(), Rejection> {
        if let Some(mut runner) = self.auth_runner.take() {
            runner.stop();
        }
        if let Some(agent) = self.config.harness {
            let prompt = agent_auth::prompt_for(
                agent,
                format!("{} sign-in cancelled.", agent.display_name()),
            );
            self.set_auth_prompt(Some(prompt));
        } else {
            self.set_auth_prompt(None);
        }
        Ok(())
    }

    /// Polls any active headless sign-in subprocess and transitions the session
    /// automatically when sign-in succeeds.
    pub(super) fn poll_auth_runner(&mut self) {
        let Some(events) = self.auth_runner.as_ref().map(AuthRunner::drain) else {
            return;
        };
        if events.is_empty() {
            return;
        }
        let Some((agent, method_id)) = self
            .auth_runner
            .as_ref()
            .map(|r| (r.agent, r.method_id.clone()))
        else {
            return;
        };
        let methods = agent_auth::methods_for(agent);
        for event in events {
            match event {
                AuthEvent::Progress {
                    url,
                    user_code,
                    instructions,
                    expects_code,
                } => {
                    self.set_auth_prompt(Some(AuthPrompt {
                        agent: agent.name().to_owned(),
                        agent_name: agent.display_name().to_owned(),
                        methods: methods.clone(),
                        state: AuthState::InProgress {
                            method_id: method_id.clone(),
                            url,
                            user_code,
                            instructions,
                            expects_code,
                            code_label: expects_code.then(|| "Authorization code".to_owned()),
                        },
                    }));
                }
                AuthEvent::Succeeded => {
                    self.auth_runner = None;
                    self.set_auth_prompt(None);
                    let notice = self.projector.notice(
                        NoticeLevel::Info,
                        format!("Signed in to {}. Reconnecting…", agent.display_name()),
                    );
                    self.emit(notice);
                    self.restart_after_auth();
                    break;
                }
                AuthEvent::Failed(message) => {
                    self.auth_runner = None;
                    self.set_auth_prompt(Some(AuthPrompt {
                        agent: agent.name().to_owned(),
                        agent_name: agent.display_name().to_owned(),
                        methods: methods.clone(),
                        state: AuthState::Failed { message },
                    }));
                    break;
                }
            }
        }
    }

    fn restart_after_auth(&mut self) {
        if self.transcript.harnesses.is_some() {
            self.restart();
        } else if let Some(agent) = self.config.harness {
            self.switch_after_auth(agent);
        }
    }
}
