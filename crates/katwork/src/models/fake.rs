use super::*;
use async_trait::async_trait;
use futures::{
    StreamExt,
    stream::{self, BoxStream},
};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

#[derive(Debug, Clone)]
pub enum FakeTurn {
    Chunks(Vec<ChatChunk>),
    Error(ModelError),
    Hang,
    ChunksThenHang(Vec<ChatChunk>),
}
#[derive(Clone)]
pub struct FakeProvider {
    state: Arc<Mutex<State>>,
    demo: bool,
    #[cfg(feature = "smoke-fixtures")]
    hold: std::time::Duration,
    /// Holds only the call that creates this marker file: a restarted server finds it and is not
    /// held (the smoke `KATWORK_SMOKE_HOLD_ONCE`).
    #[cfg(feature = "smoke-fixtures")]
    hold_once: Option<std::path::PathBuf>,
}
struct State {
    turns: VecDeque<FakeTurn>,
    received: Vec<ChatRequest>,
}
impl FakeProvider {
    pub fn scripted(turns: Vec<FakeTurn>) -> Self {
        Self {
            state: Arc::new(Mutex::new(State {
                turns: turns.into(),
                received: vec![],
            })),
            demo: false,
            #[cfg(feature = "smoke-fixtures")]
            hold: std::time::Duration::ZERO,
            #[cfg(feature = "smoke-fixtures")]
            hold_once: None,
        }
    }
    pub fn demo() -> Self {
        Self {
            demo: true,
            ..Self::scripted(vec![])
        }
    }
    #[cfg(feature = "smoke-fixtures")]
    pub fn demo_held(hold: std::time::Duration) -> Self {
        Self {
            hold,
            ..Self::demo()
        }
    }
    /// Holds the first call, in the process that creates `marker`, for `hold` (a bound well past
    /// any harness, so the run is stopped only by the server being killed).
    #[cfg(feature = "smoke-fixtures")]
    pub fn demo_held_once(marker: &std::path::Path, hold: std::time::Duration) -> Self {
        Self {
            hold,
            hold_once: Some(marker.to_owned()),
            ..Self::demo()
        }
    }
    pub fn received(&self) -> Vec<ChatRequest> {
        self.state.lock().unwrap().received.clone()
    }
}
#[async_trait]
impl ModelProvider for FakeProvider {
    fn id(&self) -> &str {
        "fake"
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            tools: true,
            residency: Residency::Local,
            synthetic: self.demo,
        }
    }
    async fn stream(
        &self,
        req: ChatRequest,
    ) -> Result<BoxStream<'static, Result<ChatChunk, ModelError>>, ModelError> {
        let mut state = self.state.lock().unwrap();
        let turn = if self.demo {
            let thai = req
                .messages
                .iter()
                .rev()
                .find_map(|msg| match msg {
                    ChatMsg::User { content, .. } => Some(content),
                    _ => None,
                })
                .is_some_and(|text| text.chars().any(|c| ('\u{0e00}'..='\u{0e7f}').contains(&c)));
            let content = if thai {
                "สวัสดี ฉันคือผู้ช่วย AI ของทีม พร้อมช่วยคุณวางแผนและจัดการงาน"
            } else {
                "Hello! I am your team's AI assistant. I can help you plan and organize your work."
            }
            .to_owned();
            FakeTurn::Chunks(vec![
                ChatChunk::TextDelta(content.clone()),
                ChatChunk::Usage(Usage::default()),
                ChatChunk::Done {
                    stop: StopKind::EndTurn,
                    turn: AssistantTurn {
                        content,
                        tool_calls: vec![],
                        replay: None,
                    },
                },
            ])
        } else {
            state.received.push(req);
            state
                .turns
                .pop_front()
                .unwrap_or(FakeTurn::Error(ModelError::ProviderUnavailable))
        };
        match turn {
            FakeTurn::Error(error) => Err(error),
            FakeTurn::Chunks(chunks) => {
                let chunks = stream::iter(chunks.into_iter().map(Ok));
                #[cfg(feature = "smoke-fixtures")]
                if self.demo && !self.hold.is_zero() {
                    let hold = match &self.hold_once {
                        // create_new succeeds once: a later call or a restart finds the marker
                        // (AlreadyExists) and is not held. Any other error is a broken fixture.
                        Some(marker) => {
                            match std::fs::OpenOptions::new()
                                .write(true)
                                .create_new(true)
                                .open(marker)
                            {
                                Ok(_) => self.hold,
                                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                                    std::time::Duration::ZERO
                                }
                                Err(error) => {
                                    tracing::error!(target: "katwork::smoke", %error, marker = %marker.display(), "smoke_hold_marker_failed");
                                    return Err(ModelError::ProviderUnavailable);
                                }
                            }
                        }
                        None => self.hold,
                    };
                    return Ok(async_stream::stream! {
                        tracing::debug!(target: "katwork::smoke", "smoke_fixture_started");
                        tracing::trace!(target: "rig::smoke", "smoke_dependency_probe");
                        tokio::time::sleep(hold).await;
                        for await chunk in chunks { yield chunk; }
                    }
                    .boxed());
                }
                Ok(chunks.boxed())
            }
            FakeTurn::Hang => Ok(stream::pending().boxed()),
            FakeTurn::ChunksThenHang(chunks) => Ok(stream::iter(chunks.into_iter().map(Ok))
                .chain(stream::pending())
                .boxed()),
        }
    }
}
