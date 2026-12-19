import { Text, View } from "nsh";
import type { ReclaimProofView } from "agents-hub";
import { styles } from "../../theme/styles";

function ProofRow(props: { field: string; value: string }) {
  return (
    <View style={styles.proofRow}>
      <Text style={styles.proofKey}>{props.field}</Text>
      <Text testID={`reclaim-${props.field}`} style={styles.proofValue}>
        {props.value}
      </Text>
    </View>
  );
}

export function ReclaimCard(props: { proof: ReclaimProofView }) {
  return (
    <View testID="reclaim-proof" style={styles.successBox}>
      <Text style={styles.successTitle}>ReclaimProofView</Text>
      <ProofRow field="reason" value={props.proof.reason} />
      <ProofRow field="class" value={props.proof.class} />
      <ProofRow field="cleanup" value={props.proof.cleanup} />
      <ProofRow field="treeExit" value={props.proof.treeExit} />
      <ProofRow field="survivors" value={String(props.proof.survivors)} />
      <ProofRow field="leaderExit" value={props.proof.leaderExit} />
      <ProofRow field="abort" value={props.proof.abort} />
      <ProofRow field="escalatedToKill" value={String(props.proof.escalatedToKill)} />
    </View>
  );
}
