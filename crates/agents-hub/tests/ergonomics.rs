//! Contract tests for discover_summary, doctor, stream_once and portable output schema validation.

use serde_json::json;

#[cfg(unix)]
mod fixtures {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use agents_hub::discovery::DiscoveryOptions;
    use agents_hub::manifest::Manifest;
    use agents_hub::{
        AbortObservation, AdaptationReason, AdaptationStatus, AgentsHub, Attestation, Capabilities,
        CatalogTier, Cleanup, DoctorOptions, Driver, DriverId, FailureStage, FrameSink,
        HostAuthStatus, LeaderExit, ProbeReport, PureReasoningSupport, ReclaimProof, ReclaimReason,
        Refusal, Refused, RuntimeHandle, RuntimeRegistry, RuntimeStatus, RuntimeSummary, Session,
        SessionHandle, SessionOptions, SessionProfile, StopReason, StructuredShotSupport,
        Transport, TreeExit, TrustFailureReason, TurnFrame, TurnOutcome, TurnRequest,
        VerifiedRuntime,
    };

    fn acp_transport() -> Transport {
        Transport::Acp { args: Vec::new() }
    }

    fn manifest() -> Manifest {
        Manifest::parse(
            r#"{
                "version": 2,
                "entries": [
                    {
                        "id": "fixture",
                        "display_name": "Fixture Agent",
                        "homepage": "https://fixture.example/agent",
                        "login_hint": "Run `fixture login`.",
                        "install_hint": "Install fixture-agent from the package manager.",
                        "command": "fixture-agent",
                        "aliases": ["fx"],
                        "bindings": [{"id": "agentic", "profiles": ["agentic"], "transport": {"acp": {"args": []}}}]
                    },
                    {
                        "id": "untrusted",
                        "display_name": "Untrusted Agent",
                        "command": "fixture-untrusted",
                        "bindings": [{"id": "agentic", "profiles": ["agentic"], "transport": {"acp": {"args": []}}}]
                    },
                    {
                        "id": "missing",
                        "display_name": "Missing Agent",
                        "install_hint": "Install missing-agent from the package manager.",
                        "command": "fixture-missing",
                        "bindings": [{"id": "agentic", "profiles": ["agentic"], "transport": {"acp": {"args": []}}}]
                    }
                ]
            }"#,
        )
        .expect("fixture manifest")
    }

    fn executable(dir: &Path, name: &str, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, b"#!/bin/sh\n").expect("write fixture");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode))
            .expect("fixture permissions");
    }

    fn bin_dir() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        executable(dir.path(), "fixture-agent", 0o755);
        executable(dir.path(), "fixture-untrusted", 0o777);
        let path = dir.path().to_path_buf();
        (dir, path)
    }

    struct DoctorDriver {
        probe_calls: Arc<AtomicUsize>,
        open_calls: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl Driver for DoctorDriver {
        fn id(&self) -> DriverId {
            DriverId::Acp
        }

        fn transport(&self) -> Transport {
            acp_transport()
        }

        fn declared(&self) -> Capabilities {
            Capabilities {
                streaming: true,
                cancel: true,
                ..Capabilities::default()
            }
        }

        fn supported_profiles(&self) -> Vec<SessionProfile> {
            vec![SessionProfile::Agentic]
        }

        async fn probe(
            &self,
            runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            profile: SessionProfile,
        ) -> Result<ProbeReport, Refused> {
            self.probe_calls.fetch_add(1, Ordering::SeqCst);
            let support = self.support();
            Ok(ProbeReport::new(
                runtime.clone(),
                self.id(),
                profile,
                support.to_capabilities(),
                support,
                self.supported_profiles(),
                PureReasoningSupport::all(agents_hub::CapabilitySupport::ProtocolUnsupported),
                StructuredShotSupport::all(agents_hub::CapabilitySupport::ProtocolUnsupported),
                HostAuthStatus::Ready,
                Duration::from_millis(1),
            ))
        }

        async fn open(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _options: SessionOptions,
        ) -> Result<Box<dyn Session>, Refused> {
            self.open_calls.fetch_add(1, Ordering::SeqCst);
            Err(Refusal::Unsupported.into())
        }
    }

    fn hub_with_driver() -> (AgentsHub, Arc<AtomicUsize>, Arc<AtomicUsize>) {
        let probe_calls = Arc::new(AtomicUsize::new(0));
        let open_calls = Arc::new(AtomicUsize::new(0));
        let hub = AgentsHub::with_drivers(
            vec![Arc::new(DoctorDriver {
                probe_calls: Arc::clone(&probe_calls),
                open_calls: Arc::clone(&open_calls),
            })],
            std::env::temp_dir(),
        )
        .with_manifest(manifest());
        (hub, probe_calls, open_calls)
    }

    #[tokio::test]
    async fn discover_summary_joins_metadata_adaptation_and_verdicts() {
        let (_dir, bin) = bin_dir();
        let (hub, _, _) = hub_with_driver();
        let summaries = hub
            .discover_summary(DiscoveryOptions::new().with_extra_dirs(vec![bin.clone()]))
            .await
            .expect("discover summary");
        assert_eq!(summaries.len(), 3);

        let fixture = &summaries[0];
        assert_eq!(fixture.entry, "fixture");
        assert_eq!(fixture.display_name.as_deref(), Some("Fixture Agent"));
        assert_eq!(
            fixture.homepage.as_deref(),
            Some("https://fixture.example/agent")
        );
        assert_eq!(fixture.login_hint.as_deref(), Some("Run `fixture login`."));
        assert_eq!(
            fixture.install_hint.as_deref(),
            Some("Install fixture-agent from the package manager.")
        );
        assert_eq!(fixture.status, RuntimeStatus::Verified);
        assert!(fixture.runtime.is_some());
        assert_eq!(fixture.trust_failure_reason, None);
        assert_eq!(fixture.adaptation.status, AdaptationStatus::Ready);
        assert_eq!(fixture.adaptation.reason, AdaptationReason::None);
        assert_eq!(fixture.profile_bindings.len(), 1);
        assert_eq!(fixture.profile_bindings[0].binding, "agentic");
        assert_eq!(fixture.profile_bindings[0].profile, SessionProfile::Agentic);
        assert_eq!(fixture.host_auth, HostAuthStatus::Unobserved);
        assert_eq!(fixture.catalog_tier, CatalogTier::Unavailable);
        assert_eq!(
            fixture.adaptation.profile_bindings,
            fixture.profile_bindings
        );

        let untrusted = &summaries[1];
        assert_eq!(untrusted.entry, "untrusted");
        assert_eq!(untrusted.status, RuntimeStatus::Untrusted);
        assert!(untrusted.runtime.is_none());
        assert_eq!(
            untrusted.trust_failure_reason,
            Some(TrustFailureReason::WorldWritable)
        );
        assert_eq!(untrusted.adaptation.status, AdaptationStatus::ProbeFailed);
        assert_eq!(untrusted.adaptation.reason, AdaptationReason::UntrustedFile);

        let missing = &summaries[2];
        assert_eq!(missing.entry, "missing");
        assert_eq!(missing.status, RuntimeStatus::NotInstalled);
        assert_eq!(missing.adaptation.status, AdaptationStatus::Unadapted);
        assert_eq!(missing.adaptation.reason, AdaptationReason::NotInstalled);
        assert_eq!(missing.catalog_tier, CatalogTier::Unavailable);

        let encoded = serde_json::to_string(&summaries).expect("serialize summaries");
        assert!(!encoded.contains(&bin.display().to_string()));
        let token = fixture
            .runtime
            .as_ref()
            .expect("verified fixture handle")
            .as_str()
            .to_owned();
        assert!(token.starts_with("rt_"));
        assert!(!encoded.contains(&token), "JSON leaked runtime token");
        assert!(!encoded.contains("rt_"), "JSON leaked runtime token prefix");
        let debug = format!("{summaries:?}");
        assert!(!debug.contains(&token), "Debug leaked runtime token");
        assert!(!debug.contains("rt_"), "Debug leaked runtime token prefix");
        let _: Vec<RuntimeSummary> = serde_json::from_str(&encoded).expect("round trip");
    }

    #[tokio::test]
    async fn doctor_probes_without_prompt_and_reports_sanitized_fix_hints() {
        let (_dir, bin) = bin_dir();
        let (hub, probe_calls, open_calls) = hub_with_driver();
        let report = hub
            .doctor(
                DoctorOptions::new()
                    .with_discovery(DiscoveryOptions::new().with_extra_dirs(vec![bin.clone()]))
                    .with_probe(true),
            )
            .await
            .expect("doctor report");
        assert_eq!(report.entries.len(), 3);
        assert_eq!(probe_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            open_calls.load(Ordering::SeqCst),
            0,
            "doctor must never open a session or send a prompt"
        );

        let fixture = &report.entries[0];
        assert_eq!(fixture.entry, "fixture");
        assert_eq!(fixture.status, RuntimeStatus::Verified);
        assert_eq!(fixture.probe_profile, Some(SessionProfile::Agentic));
        assert_eq!(fixture.probe_host_auth, Some(HostAuthStatus::Ready));
        assert_eq!(fixture.host_auth, HostAuthStatus::Ready);
        assert!(fixture.probe_latency_ms.is_some());
        assert_eq!(fixture.probe_failure_stage, None);
        assert_eq!(fixture.probe_refusal, None);
        assert_eq!(fixture.fix_hint, None);

        let untrusted = &report.entries[1];
        assert_eq!(
            untrusted.trust_failure_reason,
            Some(TrustFailureReason::WorldWritable)
        );
        let hint = untrusted.fix_hint.as_deref().expect("trust fix hint");
        assert!(hint.contains("world-write"), "hint: {hint}");
        assert_eq!(untrusted.probe_profile, None);

        let missing = &report.entries[2];
        assert_eq!(missing.status, RuntimeStatus::NotInstalled);
        assert_eq!(
            missing.fix_hint.as_deref(),
            Some("Install missing-agent from the package manager.")
        );

        let encoded = serde_json::to_string(&report).expect("serialize doctor report");
        assert!(!encoded.contains(&bin.display().to_string()));
        assert!(!encoded.contains("--prompt"));
        assert!(!encoded.contains("API_KEY"));
        let token = fixture
            .runtime
            .as_ref()
            .expect("verified fixture handle")
            .as_str()
            .to_owned();
        assert!(token.starts_with("rt_"));
        assert!(
            !encoded.contains(&token),
            "doctor JSON leaked runtime token"
        );
        assert!(
            !encoded.contains("rt_"),
            "doctor JSON leaked runtime token prefix"
        );
        let debug = format!("{report:?}");
        assert!(!debug.contains(&token), "doctor Debug leaked runtime token");
        assert!(
            !debug.contains("rt_"),
            "doctor Debug leaked runtime token prefix"
        );
    }

    #[tokio::test]
    async fn doctor_filters_by_id_or_alias_and_rejects_blank_or_unknown() {
        let (_dir, bin) = bin_dir();
        let (hub, _, _) = hub_with_driver();
        let discovery = DiscoveryOptions::new().with_extra_dirs(vec![bin]);
        let report = hub
            .doctor(
                DoctorOptions::new()
                    .with_discovery(discovery.clone())
                    .with_entry(Some("  FX ".to_owned())),
            )
            .await
            .expect("alias filter");
        assert_eq!(report.entries.len(), 1);
        assert_eq!(report.entries[0].entry, "fixture");

        for (filter, label) in [("  ", "blank filter"), ("no-such-entry", "unknown filter")] {
            let error = hub
                .doctor(DoctorOptions::new().with_entry(Some(filter.to_owned())))
                .await
                .expect_err(label);
            assert_eq!(error.code, Refusal::InvalidInput, "{label}");
        }
    }

    struct StreamOnceDriver {
        turn: StreamTurn,
        close: StreamClose,
        closed: Arc<AtomicUsize>,
    }

    #[derive(Clone)]
    enum StreamTurn {
        Frames(usize),
        Fail(Refusal),
        FailUndispatched(Refusal),
        Pending,
    }

    #[derive(Clone)]
    enum StreamClose {
        Proof(ReclaimProof),
        Fail(Refusal),
    }

    struct StreamOnceSession {
        turn: StreamTurn,
        close: StreamClose,
        closed: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl Driver for StreamOnceDriver {
        fn id(&self) -> DriverId {
            DriverId::OmpRpc
        }

        fn transport(&self) -> Transport {
            rpc_transport()
        }

        fn declared(&self) -> Capabilities {
            Capabilities {
                streaming: true,
                cancel: true,
                ..Capabilities::default()
            }
        }

        fn supported_profiles(&self) -> Vec<SessionProfile> {
            vec![SessionProfile::Agentic]
        }

        async fn probe(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _profile: SessionProfile,
        ) -> Result<ProbeReport, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn open(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _options: SessionOptions,
        ) -> Result<Box<dyn Session>, Refused> {
            Ok(Box::new(StreamOnceSession {
                turn: self.turn.clone(),
                close: self.close.clone(),
                closed: Arc::clone(&self.closed),
            }))
        }
    }

    #[async_trait::async_trait]
    impl Session for StreamOnceSession {
        fn id(&self) -> SessionHandle {
            SessionHandle::mint()
        }

        fn capabilities(&self) -> Capabilities {
            Capabilities {
                streaming: true,
                cancel: true,
                ..Capabilities::default()
            }
        }

        async fn attest(&self) -> Result<Attestation, Refused> {
            Err(Refusal::Unsupported.into())
        }

        async fn turn(
            &self,
            request: TurnRequest,
            sink: &mut dyn FrameSink,
        ) -> Result<TurnOutcome, Refused> {
            match &self.turn {
                StreamTurn::Frames(count) => {
                    for index in 0..*count {
                        sink.push(TurnFrame::Text {
                            delta: format!("frame-{index}"),
                        })?;
                    }
                    Ok(TurnOutcome {
                        stop: StopReason::EndTurn,
                        usage: Some(agents_hub::Usage::new(3, 7)),
                    })
                }
                StreamTurn::Fail(code) => {
                    let _ = request;
                    Err(Refused::new(*code, "fixture turn failure").with_prompt_dispatched(true))
                }
                StreamTurn::FailUndispatched(code) => {
                    let _ = request;
                    Err(Refused::new(*code, "fixture undispatched failure"))
                }
                StreamTurn::Pending => {
                    let _ = request;
                    let _ = sink;
                    std::future::pending().await
                }
            }
        }

        async fn cancel(&self) -> Result<(), Refused> {
            Ok(())
        }

        async fn close(&self) -> Result<ReclaimProof, Refused> {
            self.closed.fetch_add(1, Ordering::SeqCst);
            match &self.close {
                StreamClose::Proof(proof) => Ok(proof.clone()),
                StreamClose::Fail(code) => Err((*code).into()),
            }
        }
    }

    fn rpc_transport() -> Transport {
        Transport::Rpc {
            protocol: "stream-once-test".to_owned(),
            args: Vec::new(),
        }
    }

    fn clean_proof() -> ReclaimProof {
        ReclaimProof::new(
            Some(4242),
            ReclaimReason::Shutdown,
            LeaderExit::Exited,
            TreeExit::Gone,
            AbortObservation::NotRequested,
            Cleanup::Done {
                escalated_to_kill: false,
            },
        )
    }

    fn runtime_for(turn: StreamTurn, close: StreamClose) -> (AgentsHub, RuntimeHandle) {
        let (hub, runtime, _) = runtime_for_with_closed(turn, close);
        (hub, runtime)
    }

    fn runtime_for_with_closed(
        turn: StreamTurn,
        close: StreamClose,
    ) -> (AgentsHub, RuntimeHandle, Arc<AtomicUsize>) {
        let dir = tempfile::tempdir().expect("tempdir");
        let executable_path = dir.path().join("fixture");
        executable(dir.path(), "fixture", 0o755);
        let bindings = vec![agents_hub::ProfileBinding::new(
            "agentic".to_owned(),
            vec![SessionProfile::Agentic],
            rpc_transport(),
        )];
        let runtime =
            VerifiedRuntime::verify("fixture".to_owned(), bindings, None, &executable_path)
                .expect("verify fixture");
        let _ = dir.keep();
        let closed = Arc::new(AtomicUsize::new(0));
        let hub = AgentsHub::with_drivers(
            vec![Arc::new(StreamOnceDriver {
                turn,
                close,
                closed: Arc::clone(&closed),
            })],
            std::env::temp_dir(),
        );
        let handle = hub.registry().issue(runtime);
        (hub, handle, closed)
    }

    fn request() -> TurnRequest {
        TurnRequest::Agentic {
            prompt: "hello".to_owned(),
        }
    }

    #[tokio::test]
    async fn stream_once_closes_on_success_and_returns_frames_and_proof() {
        let (hub, runtime) = runtime_for(StreamTurn::Frames(2), StreamClose::Proof(clean_proof()));
        let frames = Arc::new(Mutex::new(Vec::new()));
        let sink_frames = Arc::clone(&frames);
        let (outcome, proof) = hub
            .stream_once(
                &runtime,
                SessionOptions::new(hub.cwd()),
                request(),
                move |frame| {
                    sink_frames.lock().expect("frames lock").push(frame);
                    Ok(())
                },
            )
            .await
            .expect("stream_once success");
        assert_eq!(outcome.stop, StopReason::EndTurn);
        assert_eq!(outcome.usage.expect("usage").output_tokens, 7);
        assert_eq!(proof.tree_exit, TreeExit::Gone);
        assert_eq!(frames.lock().expect("frames lock").len(), 2);
    }

    #[tokio::test]
    async fn stream_once_cancellation_during_turn_still_attempts_close() {
        let (hub, runtime, closed) =
            runtime_for_with_closed(StreamTurn::Pending, StreamClose::Proof(clean_proof()));
        let timed_out = tokio::time::timeout(
            Duration::from_millis(50),
            hub.stream_once(&runtime, SessionOptions::new(hub.cwd()), request(), |_| {
                Ok(())
            }),
        )
        .await;
        assert!(timed_out.is_err(), "turn must remain pending");
        wait_for_close(&closed).await;
        assert_eq!(
            closed.load(Ordering::SeqCst),
            1,
            "cancelled stream_once must still attempt session close"
        );
    }

    #[cfg(feature = "tracing")]
    #[derive(Default)]
    struct TraceCapture {
        lines: Mutex<Vec<String>>,
    }

    #[cfg(feature = "tracing")]
    struct FieldLines<'a>(&'a mut Vec<String>);

    #[cfg(feature = "tracing")]
    impl tracing::field::Visit for FieldLines<'_> {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            self.0.push(format!("{}={value:?}", field.name()));
        }

        fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
            self.0.push(format!("{}={value}", field.name()));
        }
    }

    #[cfg(feature = "tracing")]
    impl tracing::Subscriber for TraceCapture {
        fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
            true
        }

        fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }

        fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

        fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

        fn event(&self, event: &tracing::Event<'_>) {
            let mut fields = Vec::new();
            event.record(&mut FieldLines(&mut fields));
            let mut lines = self.lines.lock().expect("trace lock");
            lines.push(format!("event:{}", event.metadata().name()));
            lines.extend(fields);
        }

        fn enter(&self, _span: &tracing::span::Id) {}

        fn exit(&self, _span: &tracing::span::Id) {}
    }

    #[tokio::test]
    async fn stream_once_cancellation_inspects_close_proof_and_handles_failures() {
        #[cfg(feature = "tracing")]
        let capture = Arc::new(TraceCapture::default());
        #[cfg(feature = "tracing")]
        {
            static INSTALLED: std::sync::Once = std::sync::Once::new();
            INSTALLED.call_once(|| {
                let _ = tracing::subscriber::set_global_default(Arc::clone(&capture));
            });
        }
        let survivors = ReclaimProof::new(
            Some(77),
            ReclaimReason::Cancelled,
            LeaderExit::Exited,
            TreeExit::Alive { survivors: vec![] },
            AbortObservation::Requested,
            Cleanup::Done {
                escalated_to_kill: true,
            },
        );
        let (hub, runtime, closed) =
            runtime_for_with_closed(StreamTurn::Pending, StreamClose::Proof(survivors));
        let timed_out = tokio::time::timeout(
            Duration::from_millis(50),
            hub.stream_once(&runtime, SessionOptions::new(hub.cwd()), request(), |_| {
                Ok(())
            }),
        )
        .await;
        assert!(timed_out.is_err(), "turn must remain pending");
        wait_for_close(&closed).await;
        assert_eq!(closed.load(Ordering::SeqCst), 1);

        #[cfg(feature = "tracing")]
        {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
            loop {
                let inspected = {
                    let lines = capture.lines.lock().expect("trace lock");
                    lines.windows(9).any(|window| {
                        window[0].starts_with("event:")
                            && window[1] == "operation=close"
                            && window[2] == "entry_id=none"
                            && window[5] == "stage=reclaim"
                            && window[7] == "refusal_code=DESCENDANTS_ALIVE"
                            && window[8] == "reclaim_class=cancelled"
                    })
                };
                if inspected {
                    break;
                }
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "cancelled close did not emit a sanitized proof failure event"
                );
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }

        let (hub, runtime, closed) = runtime_for_with_closed(
            StreamTurn::Pending,
            StreamClose::Fail(Refusal::ReclaimUnverified),
        );
        let timed_out = tokio::time::timeout(
            Duration::from_millis(50),
            hub.stream_once(&runtime, SessionOptions::new(hub.cwd()), request(), |_| {
                Ok(())
            }),
        )
        .await;
        assert!(timed_out.is_err(), "turn must remain pending");
        wait_for_close(&closed).await;
        assert_eq!(closed.load(Ordering::SeqCst), 1);
    }

    async fn wait_for_close(closed: &Arc<AtomicUsize>) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while closed.load(Ordering::SeqCst) == 0 && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    #[tokio::test]
    async fn stream_once_closes_on_turn_error_and_close_error_paths() {
        let (hub, runtime) = runtime_for(
            StreamTurn::Fail(Refusal::ProtocolError),
            StreamClose::Proof(clean_proof()),
        );
        let error = hub
            .stream_once(&runtime, SessionOptions::new(hub.cwd()), request(), |_| {
                Ok(())
            })
            .await
            .expect_err("turn error");
        assert_eq!(error.code, Refusal::ProtocolError);
        assert!(error.prompt_dispatched);
        assert_eq!(error.stage(), Some(FailureStage::Stream));

        let (hub, runtime) = runtime_for(
            StreamTurn::FailUndispatched(Refusal::Unsupported),
            StreamClose::Proof(clean_proof()),
        );
        let error = hub
            .stream_once(&runtime, SessionOptions::new(hub.cwd()), request(), |_| {
                Ok(())
            })
            .await
            .expect_err("undispatched turn error");
        assert_eq!(error.code, Refusal::Unsupported);
        assert!(!error.prompt_dispatched);
        assert_eq!(error.stage(), Some(FailureStage::PromptDispatch));

        let (hub, runtime) = runtime_for(
            StreamTurn::Frames(1),
            StreamClose::Fail(Refusal::ReclaimUnverified),
        );
        let error = hub
            .stream_once(&runtime, SessionOptions::new(hub.cwd()), request(), |_| {
                Ok(())
            })
            .await
            .expect_err("close error");
        assert_eq!(error.code, Refusal::ReclaimUnverified);
        assert!(error.prompt_dispatched);

        let (hub, runtime) = runtime_for(
            StreamTurn::Fail(Refusal::Timeout),
            StreamClose::Fail(Refusal::ReclaimUnverified),
        );
        let error = hub
            .stream_once(&runtime, SessionOptions::new(hub.cwd()), request(), |_| {
                Ok(())
            })
            .await
            .expect_err("combined error");
        assert_eq!(error.code, Refusal::ReclaimUnverified);
        assert!(error.message.contains("fixture turn failure"));
        assert!(error.source.is_some());

        let (hub, runtime) = runtime_for(StreamTurn::Frames(2), StreamClose::Proof(clean_proof()));
        let error = hub
            .stream_once(&runtime, SessionOptions::new(hub.cwd()), request(), |_| {
                Err(Refusal::HandleClosed.into())
            })
            .await
            .expect_err("callback refusal");
        assert_eq!(error.code, Refusal::HandleClosed);
    }

    #[tokio::test]
    async fn stream_once_inspects_reclaim_proof_for_survivors_and_unverified_cleanup() {
        let survivors = ReclaimProof::new(
            Some(99),
            ReclaimReason::Shutdown,
            LeaderExit::Exited,
            TreeExit::Alive { survivors: vec![] },
            AbortObservation::NotRequested,
            Cleanup::Done {
                escalated_to_kill: true,
            },
        );
        let (hub, runtime) = runtime_for(StreamTurn::Frames(1), StreamClose::Proof(survivors));
        let error = hub
            .stream_once(&runtime, SessionOptions::new(hub.cwd()), request(), |_| {
                Ok(())
            })
            .await
            .expect_err("survivors refused");
        assert_eq!(error.code, Refusal::DescendantsAlive);
        assert_eq!(error.stage(), Some(agents_hub::FailureStage::Reclaim));

        let unverified = ReclaimProof::new(
            Some(99),
            ReclaimReason::Shutdown,
            LeaderExit::Gone,
            TreeExit::ZombiesOnly,
            AbortObservation::NotRequested,
            Cleanup::Failed {
                detail: "cleanup failed".to_owned(),
            },
        );
        let (hub, runtime) = runtime_for(StreamTurn::Frames(1), StreamClose::Proof(unverified));
        let error = hub
            .stream_once(&runtime, SessionOptions::new(hub.cwd()), request(), |_| {
                Ok(())
            })
            .await
            .expect_err("unverified cleanup refused");
        assert_eq!(error.code, Refusal::ReclaimUnverified);
        assert_eq!(error.stage(), Some(agents_hub::FailureStage::Reclaim));
    }

    #[tokio::test]
    async fn find_runtime_with_options_scans_only_requested_entry() {
        let (_dir, bin) = bin_dir();
        let (hub, _, _) = hub_with_driver();
        let options = DiscoveryOptions::new().with_extra_dirs(vec![bin]);
        let found = hub
            .find_runtime_with_options("  FX ", options.clone())
            .await
            .expect("find runtime")
            .expect("alias verified");
        assert_eq!(
            hub.registry()
                .resolve(&found)
                .expect("resolve handle")
                .entry_id,
            "fixture"
        );
        assert!(
            hub.find_runtime_with_options("no-such-entry", options)
                .await
                .expect("unknown entry")
                .is_none()
        );
    }

    #[tokio::test]
    async fn doctor_entry_filter_probes_only_the_selected_entry() {
        let (_dir, bin) = bin_dir();
        let (hub, probe_calls, _) = hub_with_driver();
        let report = hub
            .doctor(
                DoctorOptions::new()
                    .with_discovery(DiscoveryOptions::new().with_extra_dirs(vec![bin]))
                    .with_probe(true)
                    .with_entry(Some("FX".to_owned())),
            )
            .await
            .expect("filtered doctor report");
        assert_eq!(report.entries.len(), 1);
        assert_eq!(report.entries[0].entry, "fixture");
        assert_eq!(
            report.entries[0].probe_host_auth,
            Some(HostAuthStatus::Ready)
        );
        assert_eq!(probe_calls.load(Ordering::SeqCst), 1);
    }

    struct BarrierDriver {
        barrier: Arc<tokio::sync::Barrier>,
        probe_calls: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl Driver for BarrierDriver {
        fn id(&self) -> DriverId {
            DriverId::Acp
        }

        fn transport(&self) -> Transport {
            acp_transport()
        }

        fn declared(&self) -> Capabilities {
            Capabilities {
                streaming: true,
                cancel: true,
                ..Capabilities::default()
            }
        }

        fn supported_profiles(&self) -> Vec<SessionProfile> {
            vec![SessionProfile::Agentic]
        }

        async fn probe(
            &self,
            runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            profile: SessionProfile,
        ) -> Result<ProbeReport, Refused> {
            self.probe_calls.fetch_add(1, Ordering::SeqCst);
            self.barrier.wait().await;
            let support = self.support();
            Ok(ProbeReport::new(
                runtime.clone(),
                self.id(),
                profile,
                support.to_capabilities(),
                support,
                self.supported_profiles(),
                PureReasoningSupport::all(agents_hub::CapabilitySupport::ProtocolUnsupported),
                StructuredShotSupport::all(agents_hub::CapabilitySupport::ProtocolUnsupported),
                HostAuthStatus::Ready,
                Duration::from_millis(1),
            ))
        }

        async fn open(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _options: SessionOptions,
        ) -> Result<Box<dyn Session>, Refused> {
            Err(Refusal::Unsupported.into())
        }
    }

    fn two_entry_manifest() -> Manifest {
        Manifest::parse(
            r#"{
                "version": 2,
                "entries": [
                    {
                        "id": "alpha",
                        "command": "fixture-alpha",
                        "bindings": [{"id": "agentic", "profiles": ["agentic"], "transport": {"acp": {"args": []}}}]
                    },
                    {
                        "id": "beta",
                        "command": "fixture-beta",
                        "bindings": [{"id": "agentic", "profiles": ["agentic"], "transport": {"acp": {"args": []}}}]
                    },
                    {
                        "id": "missing",
                        "command": "fixture-missing",
                        "bindings": [{"id": "agentic", "profiles": ["agentic"], "transport": {"acp": {"args": []}}}]
                    }
                ]
            }"#,
        )
        .expect("two-entry manifest")
    }

    #[tokio::test]
    async fn doctor_probe_runs_concurrently_and_preserves_entry_order_and_fields() {
        let dir = tempfile::tempdir().expect("tempdir");
        executable(dir.path(), "fixture-alpha", 0o755);
        executable(dir.path(), "fixture-beta", 0o755);
        let extra_dirs = vec![dir.path().to_path_buf()];
        let concurrent_calls = Arc::new(AtomicUsize::new(0));
        let serial_calls = Arc::new(AtomicUsize::new(0));
        let concurrent_hub = AgentsHub::with_drivers(
            vec![Arc::new(BarrierDriver {
                barrier: Arc::new(tokio::sync::Barrier::new(2)),
                probe_calls: Arc::clone(&concurrent_calls),
            })],
            std::env::temp_dir(),
        )
        .with_manifest(two_entry_manifest());
        let serial_hub = AgentsHub::with_drivers(
            vec![Arc::new(BarrierDriver {
                barrier: Arc::new(tokio::sync::Barrier::new(1)),
                probe_calls: Arc::clone(&serial_calls),
            })],
            std::env::temp_dir(),
        )
        .with_manifest(two_entry_manifest());
        let options = || {
            DoctorOptions::new()
                .with_discovery(DiscoveryOptions::new().with_extra_dirs(extra_dirs.clone()))
                .with_probe(true)
        };
        let concurrent =
            tokio::time::timeout(Duration::from_secs(5), concurrent_hub.doctor(options()))
                .await
                .expect("concurrent probes complete within timeout")
                .expect("concurrent doctor report");
        let serial = serial_hub
            .doctor(options())
            .await
            .expect("serial doctor report");
        assert_eq!(concurrent_calls.load(Ordering::SeqCst), 2);
        assert_eq!(serial_calls.load(Ordering::SeqCst), 2);
        let ids: Vec<&str> = concurrent
            .entries
            .iter()
            .map(|entry| entry.entry.as_str())
            .collect();
        assert_eq!(ids, ["alpha", "beta", "missing"]);
        for entry in &concurrent.entries[..2] {
            assert_eq!(entry.probe_profile, Some(SessionProfile::Agentic));
            assert_eq!(entry.probe_host_auth, Some(HostAuthStatus::Ready));
            assert_eq!(entry.host_auth, HostAuthStatus::Ready);
            assert!(entry.probe_latency_ms.is_some());
            assert_eq!(entry.probe_failure_stage, None);
            assert_eq!(entry.probe_refusal, None);
        }
        assert_eq!(concurrent.entries[2].probe_profile, None);
        let strip = |report: agents_hub::DoctorReport| {
            let mut entries = report.entries;
            for entry in &mut entries {
                entry.probe_latency_ms = None;
                entry.runtime = None;
            }
            entries
        };
        assert_eq!(strip(concurrent), strip(serial));
    }

    struct BoundedProbeDriver {
        in_flight: Arc<AtomicUsize>,
        max_in_flight: Arc<AtomicUsize>,
        probe_calls: Arc<AtomicUsize>,
        gate: Arc<tokio::sync::Semaphore>,
    }

    #[async_trait::async_trait]
    impl Driver for BoundedProbeDriver {
        fn id(&self) -> DriverId {
            DriverId::Acp
        }

        fn transport(&self) -> Transport {
            acp_transport()
        }

        fn declared(&self) -> Capabilities {
            Capabilities {
                streaming: true,
                cancel: true,
                ..Capabilities::default()
            }
        }

        fn supported_profiles(&self) -> Vec<SessionProfile> {
            vec![SessionProfile::Agentic]
        }

        async fn probe(
            &self,
            runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            profile: SessionProfile,
        ) -> Result<ProbeReport, Refused> {
            self.probe_calls.fetch_add(1, Ordering::SeqCst);
            let current = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_in_flight.fetch_max(current, Ordering::SeqCst);
            let permit = self.gate.acquire().await.expect("probe gate stays open");
            drop(permit);
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            let support = self.support();
            Ok(ProbeReport::new(
                runtime.clone(),
                self.id(),
                profile,
                support.to_capabilities(),
                support,
                self.supported_profiles(),
                PureReasoningSupport::all(agents_hub::CapabilitySupport::ProtocolUnsupported),
                StructuredShotSupport::all(agents_hub::CapabilitySupport::ProtocolUnsupported),
                HostAuthStatus::Ready,
                Duration::from_millis(1),
            ))
        }

        async fn open(
            &self,
            _runtime: &RuntimeHandle,
            _registry: &RuntimeRegistry,
            _options: SessionOptions,
        ) -> Result<Box<dyn Session>, Refused> {
            Err(Refusal::Unsupported.into())
        }
    }

    fn six_entry_manifest() -> Manifest {
        Manifest::parse(
            r#"{
                "version": 2,
                "entries": [
                    {"id": "alpha", "command": "fixture-alpha", "bindings": [{"id": "agentic", "profiles": ["agentic"], "transport": {"acp": {"args": []}}}]},
                    {"id": "beta", "command": "fixture-beta", "bindings": [{"id": "agentic", "profiles": ["agentic"], "transport": {"acp": {"args": []}}}]},
                    {"id": "gamma", "command": "fixture-gamma", "bindings": [{"id": "agentic", "profiles": ["agentic"], "transport": {"acp": {"args": []}}}]},
                    {"id": "delta", "command": "fixture-delta", "bindings": [{"id": "agentic", "profiles": ["agentic"], "transport": {"acp": {"args": []}}}]},
                    {"id": "epsilon", "command": "fixture-epsilon", "bindings": [{"id": "agentic", "profiles": ["agentic"], "transport": {"acp": {"args": []}}}]},
                    {"id": "zeta", "command": "fixture-zeta", "bindings": [{"id": "agentic", "profiles": ["agentic"], "transport": {"acp": {"args": []}}}]}
                ]
            }"#,
        )
        .expect("six-entry manifest")
    }

    #[tokio::test]
    async fn doctor_probe_bounds_in_flight_concurrency_and_preserves_order() {
        let dir = tempfile::tempdir().expect("tempdir");
        for name in [
            "fixture-alpha",
            "fixture-beta",
            "fixture-gamma",
            "fixture-delta",
            "fixture-epsilon",
            "fixture-zeta",
        ] {
            executable(dir.path(), name, 0o755);
        }
        let extra_dirs = vec![dir.path().to_path_buf()];
        let in_flight = Arc::new(AtomicUsize::new(0));
        let max_in_flight = Arc::new(AtomicUsize::new(0));
        let probe_calls = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let hub = AgentsHub::with_drivers(
            vec![Arc::new(BoundedProbeDriver {
                in_flight: Arc::clone(&in_flight),
                max_in_flight: Arc::clone(&max_in_flight),
                probe_calls: Arc::clone(&probe_calls),
                gate: Arc::clone(&gate),
            })],
            std::env::temp_dir(),
        )
        .with_manifest(six_entry_manifest());
        let doctor_hub = hub.clone();
        let doctor = tokio::spawn(async move {
            doctor_hub
                .doctor(
                    DoctorOptions::new()
                        .with_discovery(DiscoveryOptions::new().with_extra_dirs(extra_dirs))
                        .with_probe(true),
                )
                .await
        });
        tokio::time::timeout(Duration::from_secs(2), async {
            while in_flight.load(Ordering::SeqCst) < 2 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("doctor must probe concurrently");
        for _ in 0..16 {
            tokio::task::yield_now().await;
        }
        let observed = in_flight.load(Ordering::SeqCst);
        assert!(
            (2..=4).contains(&observed),
            "in-flight probes must stay within the concurrency bound, observed {observed}"
        );
        assert!(max_in_flight.load(Ordering::SeqCst) <= 4);
        assert!(max_in_flight.load(Ordering::SeqCst) >= 2);
        gate.add_permits(64);
        let report = tokio::time::timeout(Duration::from_secs(5), doctor)
            .await
            .expect("doctor completes within timeout")
            .expect("doctor task")
            .expect("doctor report");
        assert_eq!(probe_calls.load(Ordering::SeqCst), 6);
        assert!(max_in_flight.load(Ordering::SeqCst) <= 4);
        assert!(max_in_flight.load(Ordering::SeqCst) >= 2);
        let ids: Vec<&str> = report
            .entries
            .iter()
            .map(|entry| entry.entry.as_str())
            .collect();
        assert_eq!(ids, ["alpha", "beta", "gamma", "delta", "epsilon", "zeta"]);
        for entry in &report.entries {
            assert_eq!(entry.probe_profile, Some(SessionProfile::Agentic));
            assert_eq!(entry.probe_host_auth, Some(HostAuthStatus::Ready));
            assert_eq!(entry.host_auth, HostAuthStatus::Ready);
            assert!(entry.probe_latency_ms.is_some());
            assert_eq!(entry.probe_failure_stage, None);
            assert_eq!(entry.probe_refusal, None);
        }
    }
}

#[test]
fn portable_output_schema_accepts_strict_object_subset() {
    use agents_hub::validate_portable_output_schema;

    let valid = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "additionalProperties": false,
        "required": ["answer", "note", "tags"],
        "properties": {
            "answer": {"type": "integer"},
            "note": {"type": ["string", "null"]},
            "tags": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["key", "score"],
                    "properties": {
                        "key": {"type": "string"},
                        "score": {"type": ["number", "null"]}
                    }
                }
            }
        }
    });
    validate_portable_output_schema(&valid).expect("valid portable schema");

    let empty_properties = json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {},
        "required": []
    });
    validate_portable_output_schema(&empty_properties).expect("empty strict object");

    let nullable_first = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["value"],
        "properties": {"value": {"type": ["null", "boolean"]}}
    });
    validate_portable_output_schema(&nullable_first).expect("nullable pair order");
}

#[test]
fn portable_output_schema_rejects_forbidden_keywords_under_schema_containers() {
    use agents_hub::{Refusal, validate_portable_output_schema};

    let base = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["value"],
        "properties": {"value": {"type": "string"}}
    });
    for keyword in ["$ref", "oneOf", "anyOf", "allOf", "const"] {
        for (container, pointer) in [
            ("$defs", format!("/$defs/x/{keyword}")),
            ("definitions", format!("/definitions/x/{keyword}")),
        ] {
            let mut schema = base.clone();
            schema[container] = json!({"x": {keyword: "value"}});
            let error = validate_portable_output_schema(&schema).expect_err(keyword);
            assert_eq!(error.code, Refusal::InvalidInput, "{container}/{keyword}");
            assert!(
                error.message.contains(&pointer),
                "expected pointer {pointer}: {}",
                error.message
            );
        }
        let mut schema = base.clone();
        schema["additionalProperties"] = json!({keyword: "value"});
        let error = validate_portable_output_schema(&schema).expect_err(keyword);
        assert_eq!(
            error.code,
            Refusal::InvalidInput,
            "additionalProperties {keyword}"
        );
        assert!(
            error
                .message
                .contains(&format!("/additionalProperties/{keyword}")),
            "{}",
            error.message
        );
    }

    let mut with_keyword_property = base.clone();
    with_keyword_property["$defs"] = json!({"oneOf": {"type": "string"}});
    with_keyword_property["properties"]["oneOf"] = json!({"type": "string"});
    with_keyword_property["required"] = json!(["value", "oneOf"]);
    validate_portable_output_schema(&with_keyword_property)
        .expect("$defs names and property names remain data, not keywords");
}

#[test]
fn portable_output_schema_allows_forbidden_keyword_property_names() {
    use agents_hub::validate_portable_output_schema;

    let schema = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["$ref", "oneOf", "anyOf", "allOf", "const"],
        "properties": {
            "$ref": {"type": "string"},
            "oneOf": {"type": "integer"},
            "anyOf": {"type": ["string", "null"]},
            "allOf": {"type": "boolean"},
            "const": {
                "type": "object",
                "additionalProperties": false,
                "required": ["oneOf"],
                "properties": {"oneOf": {"type": "string"}}
            }
        }
    });
    validate_portable_output_schema(&schema).expect("keyword-named properties are valid data");
}

#[test]
fn portable_output_schema_rejects_forbidden_keyword_with_json_pointer() {
    use agents_hub::{Refusal, validate_portable_output_schema};

    let base = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["answer", "note"],
        "properties": {
            "answer": {"type": "integer"},
            "note": {"type": ["string", "null"]}
        }
    });

    for keyword in ["$ref", "oneOf", "anyOf", "allOf", "const"] {
        let mut root = base.clone();
        root[keyword] = json!({"type": "string"});
        let error = validate_portable_output_schema(&root).expect_err(keyword);
        assert_eq!(error.code, Refusal::InvalidInput, "{keyword}");
        assert!(
            error.message.contains(&format!("/{keyword}")),
            "root pointer missing for {keyword}: {}",
            error.message
        );

        let mut nested = base.clone();
        nested["properties"]["note"][keyword] = json!("value");
        let error = validate_portable_output_schema(&nested).expect_err(keyword);
        assert_eq!(error.code, Refusal::InvalidInput, "nested {keyword}");
        assert!(
            error
                .message
                .contains(&format!("/properties/note/{keyword}")),
            "nested pointer missing for {keyword}: {}",
            error.message
        );
    }
}

#[test]
fn portable_output_schema_rejects_non_portable_structure_with_pointer() {
    use agents_hub::{Refusal, validate_portable_output_schema};

    let cases = [
        (
            json!({"type": "object"}),
            "/additionalProperties",
            "missing additionalProperties false",
        ),
        (
            json!({"type": "object", "additionalProperties": true}),
            "/additionalProperties",
            "additionalProperties true",
        ),
        (
            json!({"type": "string", "additionalProperties": false}),
            "/type",
            "root not object",
        ),
        (
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["answer"],
                "properties": {"answer": {"type": "integer"}, "extra": {"type": "string"}}
            }),
            "/required",
            "property not required",
        ),
        (
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["answer", "missing"],
                "properties": {"answer": {"type": "integer"}}
            }),
            "/required/1",
            "required not declared",
        ),
        (
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["answer"],
                "properties": {"answer": {"type": ["integer", "number"]}}
            }),
            "/properties/answer/type",
            "non-nullable type union",
        ),
        (
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["nested"],
                "properties": {"nested": {"type": "object", "required": ["x"], "properties": {"x": {"type": "string"}}}}
            }),
            "/properties/nested/additionalProperties",
            "nested object not strict",
        ),
        (
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["items"],
                "properties": {"items": {"type": "array", "items": {"type": "string", "oneOf": []}}}
            }),
            "/properties/items/items/oneOf",
            "forbidden keyword in items",
        ),
    ];

    for (schema, pointer, label) in cases {
        let error = validate_portable_output_schema(&schema).expect_err(label);
        assert_eq!(error.code, Refusal::InvalidInput, "{label}");
        assert!(
            error.message.contains(pointer),
            "{label} expected pointer {pointer}: {}",
            error.message
        );
    }
}

#[test]
fn portable_output_schema_requires_string_and_object_property_declarations() {
    use agents_hub::{Refusal, validate_portable_output_schema};

    for (schema, label) in [
        (
            json!({"type": "object", "additionalProperties": false, "properties": []}),
            "properties not object",
        ),
        (
            json!({"type": "object", "additionalProperties": false, "required": "answer"}),
            "required not array",
        ),
        (
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["answer"],
                "properties": {"answer": "integer"}
            }),
            "property schema not object",
        ),
    ] {
        let error = validate_portable_output_schema(&schema).expect_err(label);
        assert_eq!(error.code, Refusal::InvalidInput, "{label}");
    }
}

#[test]
fn portable_output_schema_bounds_nesting_depth() {
    use agents_hub::{Refusal, validate_portable_output_schema};

    let build_nested = |depth: usize| -> serde_json::Value {
        let mut node = json!({"type": "string"});
        for _ in 0..depth {
            node = json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["child"],
                "properties": {"child": node}
            });
        }
        node
    };

    // Depth 64 has the leaf at depth 64 (root=0), which is within the bound.
    validate_portable_output_schema(&build_nested(64)).expect("depth 64 must be accepted");

    let too_deep = build_nested(65);
    let error = validate_portable_output_schema(&too_deep).expect_err("depth 65 must fail");
    assert_eq!(error.code, Refusal::InvalidInput, "{error}");
    assert!(
        error.message.contains("depth"),
        "expected depth message: {}",
        error.message
    );

    let very_deep = build_nested(256);
    let error = validate_portable_output_schema(&very_deep).expect_err("depth 256 must fail");
    assert_eq!(error.code, Refusal::InvalidInput, "{error}");
}
