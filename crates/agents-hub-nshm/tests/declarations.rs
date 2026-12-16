use agents_hub_core::Refusal;
use nsh_core::element::description::{ExportKind, SetDescription};

fn declarations() -> SetDescription {
    SetDescription::of(&agents_hub_nshm::registry()).expect("agents-hub registry")
}

#[test]
fn opaque_declaration_surface_has_only_the_two_classes() {
    let set = declarations();
    assert_eq!(set.specifier, "agents-hub");
    assert!(set.undocumented.is_empty(), "undocumented: {:?}", set.undocumented);
    assert_eq!(set.exports_of(ExportKind::Class).collect::<Vec<_>>(), ["AgentsHub", "Session"]);
    let dts = set.declarations;
    for word in ["command", "shell", "path", "exec", "spawn", "environ", "credential", "pid"] {
        assert!(!dts.contains(word), "declaration exposes forbidden term {word}:\n{dts}");
    }
    for signature in [
        "static open(options?: OpenOptions | null): Promise<AgentsHub>",
        "discover(): Promise<DiscoveryView>",
        "capabilities(runtime: RuntimeView): CapabilityView",
        "probe(runtime: RuntimeView): Promise<ProbeView>",
        "openSession(runtime: RuntimeView, contract: ContractView): Promise<Session>",
        "ack(seq: number): void",
        "close(): Promise<void>",
        "turn(request: TurnRequestView, onFrame: (onFrame: FrameView) => void): Promise<TurnOutcomeView>",
        "cancel(): Promise<void>",
        "close(): Promise<ReclaimProofView>",
    ] {
        assert!(dts.contains(signature), "missing signature {signature}:\n{dts}");
    }
    assert_eq!(dts.matches("private constructor();").count(), 2, "constructors must be private:\n{dts}");
    assert!(dts.contains("permissionPolicy: boolean"), "missing capability field:\n{dts}");
    assert!(
        dts.contains("policy?: (value: PermissionRequestView) => PermissionDecisionView | null;"),
        "missing input-only permission callback declaration:\n{dts}"
    );
}

#[test]
fn refusal_codes_match_the_kernel_contract() {
    let codes = agents_hub_nshm::AgentsHub::refusal_codes();
    let kernel: Vec<&str> = Refusal::ALL.iter().map(|refusal| refusal.as_str()).collect();
    let exposed: Vec<&str> = codes.iter().map(|code| code.as_str()).collect();
    assert_eq!(exposed, kernel);
}
