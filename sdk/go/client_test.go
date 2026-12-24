package nomosica_test

import (
	"context"
	"encoding/json"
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

	var aheProg map[string]any
	if err := json.Unmarshal(bundle.AHEProgram, &aheProg); err != nil {
		t.Fatalf("invalid AHE JSON program: %v", err)
	}
	if aheProg["name"] != "nomosica.anchor-batch-1" {
		t.Fatalf("unexpected AHE program name: %v", aheProg["name"])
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
}
