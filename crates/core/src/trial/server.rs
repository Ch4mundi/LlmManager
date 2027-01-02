//! The program that runs the tested model: whether it still runs the same one, whether somebody else
//! uses it, and which version it is.
//!
//! Only asks questions that change nothing. Everything here waits for a program, so [`super::Run`]
//! calls it on another thread, which a cancellation does not have to wait for.

use std::collections::HashSet;
use std::process::Command;
use std::time::Duration;

use serde_json::{Value, json};

use super::TrialError;
use super::chat::Switch;
use crate::control::{Cancel, Control};
use crate::http::{self, Answer};
use crate::llama_server::State as Llama;
use crate::lm_studio;
use crate::registry::{Entry, Registry, Runner};
use crate::splash;
use crate::system::{lm_studio_processes, process_memory};

/// What was running at the start of the test
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(clippy::enum_variant_names, reason = "that is the name of the program")]
pub(super) enum Server {
    /// One process never changes its model.
    LlamaServer {
        pid: u32,
    },
    LmStudio {
        identifier: String,
        key: String,
    },
    /// One process never changes its model. The part that computes is a child of it.
    Splash {
        pid: u32,
        port: u16,
        /// How often that part had crashed before the test
        restarts: Option<u64>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Look {
    There,
    Gone(TrialError),
    /// It is just ending, or it does not answer.
    Unclear,
}

/// What the server says about itself and the model
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct About {
    pub engine: Option<String>,
    pub context: Option<u64>,
    pub switch: Option<Switch>,
}

impl Server {
    /// Finds the model of the entry if it is ready.
    pub fn find(control: &Control, entry: &Entry) -> Result<Self, TrialError> {
        match &entry.runner {
            Runner::LlamaCpp { .. } => {
                let status = control
                    .llama_status()
                    .map_err(|failure| TrialError::System(failure.reason.to_string()))?;
                let entries = Registry::load(control.paths()).ok().flatten();
                let entries = entries.map(|registry| registry.entries).unwrap_or_default();
                // Another entry can have the same file, but other flags.
                let running = status.entry(&entries).or_else(|| status.entry([entry]));
                let is_it = running.is_some_and(|running| running.key == entry.key);
                match (&status.state, status.pid) {
                    (Llama::Ready { .. }, Some(pid)) if is_it => Ok(Self::LlamaServer { pid }),
                    (Llama::Loading { .. } | Llama::Silent, _) if is_it => {
                        Err(TrialError::NotReady)
                    }
                    _ => Err(TrialError::NotRunning),
                }
            }
            Runner::LmStudio { lms_key } => {
                let name = entry.model_name();
                let instance = control.lm_studio().find(&name);
                match instance {
                    Some(instance) if instance.key.as_ref() == Some(lms_key) => {
                        Ok(Self::LmStudio {
                            identifier: name,
                            key: lms_key.clone(),
                        })
                    }
                    _ => Err(TrialError::NotRunning),
                }
            }
            Runner::Splash { .. } => match splash::serving(control.paths(), entry) {
                Some((port, pid, true)) => Ok(Self::Splash {
                    pid,
                    port,
                    restarts: splash::work(port).and_then(|work| work.restarts),
                }),
                Some(_) => Err(TrialError::NotReady),
                None => Err(TrialError::NotRunning),
            },
        }
    }

    pub fn port(&self, control: &Control) -> u16 {
        match self {
            Self::LlamaServer { .. } => control.llama_port(),
            Self::LmStudio { .. } => control.lm_studio_port(),
            Self::Splash { port, .. } => *port,
        }
    }

    /// What the questions have to name. Splash refuses a name that it does not know, and one from the
    /// terminal does not know the alias.
    pub fn model_name(&self, control: &Control, entry: &Entry) -> String {
        match self {
            Self::LlamaServer { .. } | Self::LmStudio { .. } => entry.model_name(),
            Self::Splash { .. } => splash::model_id(control.paths(), entry),
        }
    }

    /// Whether the same model is still running, and what has happened if it is not.
    pub fn look(&self, control: &Control) -> Look {
        match self {
            Self::LlamaServer { pid } => {
                let Ok(status) = control.llama_status() else {
                    return Look::Unclear;
                };
                match (&status.state, status.pid) {
                    (Llama::Ready { .. }, Some(now)) if now == *pid => Look::There,
                    (_, Some(now)) if now == *pid => Look::Unclear,
                    // launchd starts a server again after a crash.
                    (_, Some(_)) => match control.llama().has_crashed() {
                        Ok(true) => Look::Gone(TrialError::Crashed),
                        _ => Look::Gone(TrialError::Replaced),
                    },
                    (Llama::Crashed | Llama::Failed(_), None) => Look::Gone(TrialError::Crashed),
                    (_, None) => Look::Gone(if is_in_lm_studio(control) || is_in_splash(control) {
                        TrialError::Replaced
                    } else {
                        TrialError::Stopped
                    }),
                }
            }
            Self::Splash {
                pid,
                port,
                restarts,
            } => Self::look_at_splash(control, *port, *pid, *restarts),
            Self::LmStudio { identifier, key } => match control.lm_studio().status() {
                lm_studio::State::Silent | lm_studio::State::Unclear => Look::Unclear,
                lm_studio::State::Closed => Look::Gone(TrialError::Stopped),
                lm_studio::State::Running { loaded, .. } => {
                    let is_it = |other: &&lm_studio::Instance| {
                        other.identifier.as_ref() == Some(identifier)
                    };
                    match loaded.iter().find(is_it) {
                        Some(instance) if instance.key.as_ref() == Some(key) => Look::There,
                        Some(_) => Look::Gone(TrialError::Replaced),
                        None => {
                            // A model of the user may have been there from the beginning.
                            let is_other = loaded.iter().any(lm_studio::Instance::is_own);
                            let is_other =
                                is_other || is_in_llama_server(control) || is_in_splash(control);
                            Look::Gone(if is_other {
                                TrialError::Replaced
                            } else {
                                TrialError::Stopped
                            })
                        }
                    }
                }
            },
        }
    }

    fn look_at_splash(control: &Control, port: u16, pid: u32, restarts: Option<u64>) -> Look {
        let paths = control.paths();
        if !splash::is_serving(paths, port, pid) {
            let state = control.splash().status().map(|status| status.state);
            let has_failed = matches!(state, Ok(splash::State::Failed(_)));
            return Look::Gone(if has_failed || splash::has_given_up(paths, port, pid) {
                TrialError::Crashed
            } else if is_in_splash(control)
                || is_in_llama_server(control)
                || is_in_lm_studio(control)
            {
                TrialError::Replaced
            } else {
                TrialError::Stopped
            });
        }
        // After a crash, Splash starts the part that computes again and repeats the question. Without
        // this, the crash would only look like a slow answer.
        let has_crashed = splash::work(port).is_some_and(|work| {
            let more = |(now, before)| now > before;
            work.is_recovering || work.restarts.zip(restarts).is_some_and(more)
        });
        if has_crashed {
            return Look::Gone(TrialError::Crashed);
        }
        if splash::is_ready(paths, port, pid) {
            Look::There
        } else {
            Look::Unclear
        }
    }

    /// Whether the model works on a question of somebody. `None` if the server does not say it: LM
    /// Studio never does, and llama-server has a flag to switch the question off.
    pub fn is_busy(&self, port: u16) -> Option<bool> {
        match self {
            Self::LlamaServer { .. } => {}
            Self::LmStudio { .. } => return None,
            Self::Splash { .. } => return splash::work(port)?.is_busy,
        }
        let Ok(Answer::Status { code: 200, body }) = http::get(port, "/slots") else {
            return None;
        };
        let slots = body.as_array().filter(|slots| !slots.is_empty())?;
        let states = slots.iter().map(|slot| slot["is_processing"].as_bool());
        let states: Option<Vec<bool>> = states.collect();
        states.map(|states| states.contains(&true))
    }

    /// How many questions anybody has asked so far. Only Splash works on several at once, so only there
    /// nobody waits for the others, and both answers are slower.
    pub fn questions(&self, port: u16) -> Option<u64> {
        let Self::Splash { .. } = self else {
            return None;
        };
        splash::work(port)?.questions
    }

    /// Splash gives the memory of a model back after a while without a question. The next answer would
    /// then also measure how long it takes to load it again.
    pub fn has_released(&self, port: u16) -> bool {
        matches!(self, Self::Splash { .. })
            && splash::work(port).is_some_and(|work| work.has_released)
    }

    pub fn about(&self, port: u16) -> About {
        match self {
            Self::LlamaServer { .. } => {
                let Ok(Answer::Status { code: 200, body }) = http::get(port, "/props") else {
                    return About {
                        switch: Some(llama_switch()),
                        ..About::default()
                    };
                };
                About {
                    engine: body["build_info"].as_str().map(llama_engine),
                    context: body["default_generation_settings"]["n_ctx"].as_u64(),
                    switch: Some(llama_switch()),
                }
            }
            Self::Splash { pid, .. } => {
                let models = match http::get(port, "/v1/models") {
                    Ok(Answer::Status { code: 200, body }) => body,
                    _ => Value::Null,
                };
                About {
                    engine: splash::version(*pid),
                    context: models["data"][0]["context_length"].as_u64(),
                    // The same switch as for llama-server, so both read the same text.
                    switch: Some(llama_switch()),
                }
            }
            Self::LmStudio { identifier, key } => {
                let Ok(Answer::Status { code: 200, body }) = http::get(port, "/api/v1/models")
                else {
                    return About::default();
                };
                let models = body["models"].as_array().into_iter().flatten();
                let model = models.into_iter().find(|model| model["key"] == **key);
                let Some(model) = model else {
                    return About::default();
                };
                let instances = model["loaded_instances"].as_array().into_iter().flatten();
                let instance = instances
                    .into_iter()
                    .find(|instance| instance["id"] == **identifier);
                let instance = instance.unwrap_or(&Value::Null);
                About {
                    engine: instance["engine"].as_str().map(str::to_owned),
                    context: instance["config"]["context_length"].as_u64(),
                    switch: lm_studio_switch(&model["capabilities"]),
                }
            }
        }
    }

    /// Name and version of the engine of LM Studio. Only an older way to ask it names them, together
    /// with an answer of one token. `None` if it does not say it. That is no problem for the test.
    pub fn lm_studio_engine(
        &self,
        port: u16,
        timeout: Duration,
        cancel: &Cancel,
    ) -> Option<String> {
        let Self::LmStudio { identifier, .. } = self else {
            return None;
        };
        let question = json!({
            "model": identifier,
            "messages": [{ "role": "user", "content": "Say hi" }],
            "max_tokens": 1,
            "temperature": 0,
            "stream": false,
        });
        let mut answer = Vec::new();
        let take = |_, _, bytes: &[u8]| {
            answer.extend_from_slice(bytes);
            Some(timeout)
        };
        let path = "/api/v0/chat/completions";
        http::stream(port, path, &question, timeout, cancel, take).ok()?;
        let answer: Value = serde_json::from_slice(&answer).ok()?;
        let runtime = &answer["runtime"];
        let name = runtime["name"].as_str()?;
        Some(match runtime["version"].as_str() {
            Some(version) => format!("{name} {version}"),
            None => name.to_owned(),
        })
    }

    /// Everything that works for the model. LM Studio does not say which of its processes do, so all
    /// of them count.
    pub fn processes(&self) -> HashSet<u32> {
        match self {
            Self::LlamaServer { pid } => HashSet::from([*pid]),
            Self::Splash { pid, .. } => with_children(*pid),
            Self::LmStudio { .. } => {
                let processes = lm_studio_processes().into_iter();
                processes.map(|(pid, _)| pid).collect()
            }
        }
    }

    /// Without the weights for llama-server. LM Studio does not say in which of its processes a
    /// model is, so the largest one counts.
    pub fn memory(&self) -> Option<u64> {
        match self {
            Self::LlamaServer { pid } => process_memory(*pid),
            Self::LmStudio { .. } => lm_studio_processes().first().map(|(_, memory)| *memory),
            // The largest one is the part that computes.
            Self::Splash { pid, .. } => with_children(*pid)
                .into_iter()
                .filter_map(process_memory)
                .max_by_key(|memory| memory.footprint),
        }
        .map(|memory| memory.footprint)
    }
}

fn is_in_llama_server(control: &Control) -> bool {
    let status = control.llama_status();
    status.is_ok_and(|status| status.pid.is_some())
}

/// A model of the app, not one of the user
fn is_in_lm_studio(control: &Control) -> bool {
    match control.lm_studio().status() {
        lm_studio::State::Running { loaded, .. } => loaded.iter().any(lm_studio::Instance::is_own),
        _ => false,
    }
}

/// The same for the Splash of the app
fn is_in_splash(control: &Control) -> bool {
    let status = control.splash().status();
    status.is_ok_and(|status| status.pid.is_some())
}

/// A process and everything that it has started
fn with_children(pid: u32) -> HashSet<u32> {
    let mut all = HashSet::from([pid]);
    let list = Command::new("/bin/ps")
        .args(["-axo", "ppid=,pid="])
        .output();
    let list = list.map(|output| output.stdout).unwrap_or_default();
    let list = String::from_utf8_lossy(&list);
    let pairs: Vec<(u32, u32)> = list
        .lines()
        .filter_map(|line| {
            let mut numbers = line.split_whitespace().map(str::parse);
            Some((numbers.next()?.ok()?, numbers.next()?.ok()?))
        })
        .collect();
    loop {
        let before = all.len();
        let children = pairs.iter().filter(|(parent, _)| all.contains(parent));
        let children: Vec<u32> = children.map(|(_, child)| *child).collect();
        all.extend(children);
        if all.len() == before {
            return all;
        }
    }
}

pub(super) fn llama_engine(build: &str) -> String {
    format!("llama.cpp {build}")
}

/// Goes to the template of the model. One that does not know it ignores it.
fn llama_switch() -> Switch {
    ("chat_template_kwargs", json!({ "enable_thinking": false }))
}

/// Since LM Studio 0.4.8. A model that cannot switch its thinking off has no "off" in its list, and
/// one without a list does not think.
fn lm_studio_switch(capabilities: &Value) -> Option<Switch> {
    let options = capabilities["reasoning"]["allowed_options"].as_array()?;
    let can = options.iter().any(|option| option == "off");
    can.then(|| ("reasoning_effort", json!("none")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_models_that_can_do_it_are_asked_not_to_think() {
        // As LM Studio describes Gemma 4, gpt-oss-20b and Qwen3-VL-8B (December 2026)
        let gemma = json!({"vision": true, "trained_for_tool_use": true,
            "reasoning": {"allowed_options": ["off", "on"], "default": "on"}});
        assert_eq!(
            lm_studio_switch(&gemma),
            Some(("reasoning_effort", json!("none")))
        );
        let gpt = json!({"vision": false, "trained_for_tool_use": true,
            "reasoning": {"allowed_options": ["low", "medium", "high"], "default": "low"}});
        assert_eq!(lm_studio_switch(&gpt), None);
        let qwen = json!({"vision": true, "trained_for_tool_use": true});
        assert_eq!(lm_studio_switch(&qwen), None);
        assert_eq!(lm_studio_switch(&Value::Null), None);
    }
}
