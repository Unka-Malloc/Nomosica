package nomosica_test

import (
	"context"
	"math"
	"os"
	"path/filepath"
	"testing"

	nomosica "github.com/Unka-Malloc/Nomosica/sdk/go"
)

func testBinary(t *testing.T) string {
	t.Helper()
	if v := os.Getenv("NOMOSICA_TEST_BIN"); v != "" {
		return v
	}
	t.Skip("NOMOSICA_TEST_BIN not set")
	return ""
}

func TestEndToEndRuleAndProbeCalculus(t *testing.T) {
	ctx := context.Background()
	bin := testBinary(t)
	dbPath := filepath.Join(t.TempDir(), "nomosica.sqlite")

	client, err := nomosica.NewClient(nomosica.Config{
		Binary:   bin,
		Database: dbPath,
	})
	if err != nil {
		t.Fatalf("NewClient failed: %v", err)
	}
	defer client.Close()

	rec, err := client.BindAnchor(ctx, nomosica.BindAnchorRequest{
		AnchorID:        "anchor-batch-1",
		OriginHint:      "initial repository snapshot",
		GoalHint:        "implement rule calculus and pass verification",
		AllowedPrefixes: []string{"src/core/"},
		OriginVec:       []float32{0, 0, 0, 0},
		GoalVec:         []float32{1, 0, 0, 0},
	})
	if err != nil {
		t.Fatalf("BindAnchor failed: %v", err)
	}
	if rec.AnchorID != "anchor-batch-1" {
		t.Fatalf("unexpected anchor id: %s", rec.AnchorID)
	}

	bundle, err := client.CompileBundle(ctx, "anchor-batch-1", "worker-pod-1")
	if err != nil {
		t.Fatalf("CompileBundle failed: %v", err)
	}
	if len(bundle.ActiveRuleIDs) < 2 {
		t.Fatalf("expected seeded floor rules, got %v", bundle.ActiveRuleIDs)
	}

	if len(bundle.MachinePredicates) == 0 {
		t.Fatalf("expected hook-neutral machine predicates in bundle")
	}
	foundFloorPredicate := false
	for _, binding := range bundle.MachinePredicates {
		if binding.RuleID == "floor.no_destructive_git" {
			foundFloorPredicate = true
		}
	}
	if !foundFloorPredicate {
		t.Fatalf("expected floor rule predicate, got %+v", bundle.MachinePredicates)
	}

	efficiencyInput := nomosica.EfficiencyInput{
		Anchor: nomosica.GoalAnchorObservation{
			Origin:          []float32{0, 0},
			Goal:            []float32{1, 0},
			PreviousState:   []float32{0.2, 0},
			CurrentState:    []float32{0.45, 0.55},
			DeviationBudget: 0.2,
		},
		ProbeSNR:  0.95,
		Execution: nomosica.ExecutionTiming{ElapsedMS: 800, BudgetMS: 1000},
		Rework:    &nomosica.ReworkFacts{ReworkedUnits: 2, TotalUnits: 4},
		Fanout:    &nomosica.FanoutFacts{ActiveLanes: 1, ProductiveLaneLimit: 2, CoordinationOverheadRatio: 0.05},
	}
	assessment, err := client.EvaluateEfficiency(ctx, efficiencyInput)
	if err != nil {
		t.Fatalf("EvaluateEfficiency failed: %v", err)
	}
	if assessment.Topology.Action != "split" {
		t.Fatalf("expected split topology signal, got %s", assessment.Topology.Action)
	}
	if assessment.RuleGainScore >= 0 {
		t.Fatalf("expected negative rule gain for deviation, got %f", assessment.RuleGainScore)
	}

	efficiencyInput.Anchor.DeviationBudget = 1e-320
	saturated, err := client.EvaluateEfficiency(ctx, efficiencyInput)
	if err != nil {
		t.Fatalf("EvaluateEfficiency subnormal budget failed: %v", err)
	}
	if math.IsNaN(saturated.Breakdown.DeviationPressure) || math.IsInf(saturated.Breakdown.DeviationPressure, 0) {
		t.Fatalf("expected finite saturated deviation pressure, got %g", saturated.Breakdown.DeviationPressure)
	}
	if saturated.Breakdown.DeviationPressure != math.MaxFloat64 {
		t.Fatalf("expected MaxFloat64 saturation, got %g", saturated.Breakdown.DeviationPressure)
	}

	driftReport, err := client.EvaluateTurn(ctx, "anchor-batch-1", nomosica.TurnFacts{
		PodID:             "worker-pod-1",
		Summary:           "modified files outside scope",
		StateVec:          []float32{0.1, 0.9, 0, 0},
		TouchedPaths:      []string{"cmd/unrelated/main.go"},
		TotalToolCalls:    4,
		RepeatedEditCount: 2,
		ChecksPassed:      1,
	})
	if err != nil {
		t.Fatalf("EvaluateTurn drift failed: %v", err)
	}
	if driftReport.Regime != "tighten" || !driftReport.AnomalyTriggered {
		t.Fatalf("expected tighten + anomaly, got regime=%s anomaly=%v", driftReport.Regime, driftReport.AnomalyTriggered)
	}

	if err := client.ApplyRuleOp(ctx, "floor.no_destructive_git", "deactivate"); err == nil {
		t.Fatalf("expected pinned rule deactivation to be refused")
	}

	if _, err := client.BindAnchor(ctx, nomosica.BindAnchorRequest{
		AnchorID:   "anchor-observability",
		OriginHint: "observability baseline",
		GoalHint:   "export latest evaluation metrics",
		OriginVec:  []float32{0, 0},
		GoalVec:    []float32{1, 0},
	}); err != nil {
		t.Fatalf("BindAnchor observability failed: %v", err)
	}
	elapsedMS := uint64(800)
	budgetMS := uint64(1000)
	activeLanes := uint32(1)
	laneLimit := uint32(2)
	observedReport, err := client.EvaluateTurn(ctx, "anchor-observability", nomosica.TurnFacts{
		PodID:                "worker-observability",
		Summary:              "orthogonal drift with rework",
		StateVec:             []float32{0.45, 0.55},
		ElapsedMS:            &elapsedMS,
		BudgetMS:             &budgetMS,
		ReworkedUnits:        2,
		TotalUnits:           4,
		ActiveLanes:          &activeLanes,
		ProductiveLaneLimit:  &laneLimit,
		CoordinationOverhead: 0.05,
		ChecksPassed:         1,
	})
	if err != nil {
		t.Fatalf("EvaluateTurn observability failed: %v", err)
	}
	if observedReport.Efficiency == nil || observedReport.Efficiency.Topology.Action != "split" {
		t.Fatalf("expected split efficiency assessment, got %+v", observedReport.Efficiency)
	}

	snapshot, err := client.EvaluationSnapshot(ctx)
	if err != nil {
		t.Fatalf("EvaluationSnapshot failed: %v", err)
	}
	if snapshot.Schema != "nomosica.observation.v1" {
		t.Fatalf("unexpected snapshot schema: %s", snapshot.Schema)
	}
	var anchorSnapshot *nomosica.AnchorEvaluationSnapshot
	for i := range snapshot.Anchors {
		if snapshot.Anchors[i].AnchorID == "anchor-observability" {
			anchorSnapshot = &snapshot.Anchors[i]
			break
		}
	}
	if anchorSnapshot == nil {
		t.Fatalf("missing observability anchor snapshot: %+v", snapshot.Anchors)
	}
	if anchorSnapshot.LatestEvaluation == nil || anchorSnapshot.LatestEvaluation.TopologyAction != "split" {
		t.Fatalf("missing latest split evaluation: %+v", anchorSnapshot.LatestEvaluation)
	}
	if anchorSnapshot.TopologySignalCounts.Split != 1 || snapshot.TopologySignalCounts.Split != 1 {
		t.Fatalf("unexpected topology counts anchor=%+v total=%+v", anchorSnapshot.TopologySignalCounts, snapshot.TopologySignalCounts)
	}
	if len(snapshot.RuleGains) < 2 || len(snapshot.ProbeSNRs) < 2 {
		t.Fatalf("expected rule gain and probe SNR series, got rules=%d probes=%d", len(snapshot.RuleGains), len(snapshot.ProbeSNRs))
	}
}
