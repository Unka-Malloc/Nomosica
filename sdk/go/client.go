package nomosica

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync"
)

const Protocol = "nomosica.runtime.v1"

var (
	ErrConfiguration = errors.New("nomosica_configuration_invalid")
	ErrClosed        = errors.New("nomosica_client_closed")
	ErrStart         = errors.New("nomosica_process_start_failed")
	ErrTransport     = errors.New("nomosica_transport_failed")
	ErrProtocol      = errors.New("nomosica_protocol_invalid")
)

type Config struct {
	Binary   string
	Database string
	ExtraEnv []string
}

type RemoteError struct {
	Code   string `json:"code"`
	Reason string `json:"reason"`
}

func (e *RemoteError) Error() string {
	if e.Reason == "" {
		return e.Code
	}
	return e.Code + ": " + e.Reason
}

type Client struct {
	config    Config
	gate      chan struct{}
	closed    chan struct{}
	closeOnce sync.Once
	cmd       *exec.Cmd
	stdin     io.WriteCloser
	stdout    io.ReadCloser
	scanner   *bufio.Scanner
	seq       uint64
}

type requestEnvelope struct {
	Protocol string `json:"protocol"`
	ID       uint64 `json:"id"`
	Op       string `json:"op"`
	Payload  any    `json:"payload,omitempty"`
}

type responseEnvelope struct {
	Protocol string          `json:"protocol"`
	ID       uint64          `json:"id"`
	OK       bool            `json:"ok"`
	Result   json.RawMessage `json:"result"`
	Error    *RemoteError    `json:"error"`
}

type BindAnchorRequest struct {
	AnchorID        string    `json:"anchor_id"`
	OriginHint      string    `json:"origin_hint"`
	GoalHint        string    `json:"goal_hint"`
	AllowedPrefixes []string  `json:"allowed_prefixes,omitempty"`
	OriginVec       []float32 `json:"origin_vec,omitempty"`
	GoalVec         []float32 `json:"goal_vec,omitempty"`
}

type AnchorRecord struct {
	AnchorID      string  `json:"anchor_id"`
	SettlementKey string  `json:"settlement_key"`
	LastDevNorm   float64 `json:"last_dev_norm"`
	RadiusBound   float64 `json:"radius_bound"`
	EvalSeq       uint64  `json:"eval_seq"`
}

type MachinePredicateBinding struct {
	RuleID    string          `json:"rule_id"`
	Predicate json.RawMessage `json:"predicate"`
}

type PodGovernanceBundle struct {
	AnchorID          string                    `json:"anchor_id"`
	SettlementKey     string                    `json:"settlement_key"`
	PodID             string                    `json:"pod_id"`
	RadiusBound       float64                   `json:"radius_bound"`
	ActiveRuleIDs     []string                  `json:"active_rule_ids"`
	ActiveProbeIDs    []string                  `json:"active_probe_ids"`
	PromptEnvelope    string                    `json:"prompt_envelope"`
	MachinePredicates []MachinePredicateBinding `json:"machine_predicates"`
}

type TurnFacts struct {
	PodID                   string    `json:"pod_id"`
	Summary                 string    `json:"summary"`
	StateVec                []float32 `json:"state_vec,omitempty"`
	ExternalOutcomeAccepted *bool     `json:"external_outcome_accepted,omitempty"`
	TouchedPaths            []string  `json:"touched_paths,omitempty"`
	ExecutedCommands        []string  `json:"executed_commands,omitempty"`
	TotalToolCalls          uint32    `json:"total_tool_calls"`
	FailedToolCalls         uint32    `json:"failed_tool_calls"`
	RepeatedEditCount       uint32    `json:"repeated_edit_count"`
	ChecksPassed            uint32    `json:"checks_passed"`
	ChecksFailed            uint32    `json:"checks_failed"`
	PrevChecksPassed        uint32    `json:"prev_checks_passed"`
	ActiveTokens            uint64    `json:"active_tokens"`
	IdleTokens              uint64    `json:"idle_tokens"`
	EscapedDefect           bool      `json:"escaped_defect"`
	ElapsedMS               *uint64   `json:"elapsed_ms,omitempty"`
	BudgetMS                *uint64   `json:"budget_ms,omitempty"`
	ReworkedUnits           uint32    `json:"reworked_units,omitempty"`
	TotalUnits              uint32    `json:"total_units,omitempty"`
	ActiveLanes             *uint32   `json:"active_lanes,omitempty"`
	ProductiveLaneLimit     *uint32   `json:"productive_lane_limit,omitempty"`
	CoordinationOverhead    float64   `json:"coordination_overhead_ratio,omitempty"`
}

type LifecycleChange struct {
	TargetKind string `json:"target_kind"`
	ItemID     string `json:"item_id"`
	Op         string `json:"op"`
	From       string `json:"from"`
	To         string `json:"to"`
	Reason     string `json:"reason"`
}

type PromotionProposal struct {
	ProposalID          string  `json:"proposal_id"`
	RuleID              string  `json:"rule_id"`
	FromSettlement      string  `json:"from_settlement"`
	GainEMA             float64 `json:"gain_ema"`
	PositiveSettlements uint32  `json:"positive_settlements"`
	Status              string  `json:"status"`
}

type EvaluationReport struct {
	AnchorID           string                `json:"anchor_id"`
	SettlementKey      string                `json:"settlement_key"`
	EvalSeq            uint64                `json:"eval_seq"`
	StepEffective      bool                  `json:"step_effective"`
	ProbeQuality       float64               `json:"probe_quality"`
	DeviationNorm      float64               `json:"deviation_norm"`
	RadiusBound        float64               `json:"radius_bound"`
	Regime             string                `json:"regime"`
	AnomalyTriggered   bool                  `json:"anomaly_triggered"`
	Changes            []LifecycleChange     `json:"changes"`
	PromotionProposals []PromotionProposal   `json:"promotion_proposals"`
	Efficiency         *EfficiencyAssessment `json:"efficiency,omitempty"`
}

type GoalAnchorObservation struct {
	Origin          []float32 `json:"origin"`
	Goal            []float32 `json:"goal"`
	PreviousState   []float32 `json:"previous_state"`
	CurrentState    []float32 `json:"current_state"`
	DeviationBudget float64   `json:"deviation_budget"`
}

type ExecutionTiming struct {
	ElapsedMS uint64 `json:"elapsed_ms"`
	BudgetMS  uint64 `json:"budget_ms"`
}

type ReworkFacts struct {
	ReworkedUnits uint32 `json:"reworked_units"`
	TotalUnits    uint32 `json:"total_units"`
}

type FanoutFacts struct {
	ActiveLanes               uint32  `json:"active_lanes"`
	ProductiveLaneLimit       uint32  `json:"productive_lane_limit"`
	CoordinationOverheadRatio float64 `json:"coordination_overhead_ratio"`
}

type TopologyThresholds struct {
	SplitDeviationPressure   float64 `json:"split_deviation_pressure"`
	SplitReworkRatio         float64 `json:"split_rework_ratio"`
	JoinFanoutPressure       float64 `json:"join_fanout_pressure"`
	JoinCoordinationOverhead float64 `json:"join_coordination_overhead"`
	StagnationProgressDelta  float64 `json:"stagnation_progress_delta"`
	StagnationElapsedRatio   float64 `json:"stagnation_elapsed_ratio"`
	AggregateProgressDelta   float64 `json:"aggregate_progress_delta"`
	AggregateProbeSNR        float64 `json:"aggregate_probe_snr"`
}

type EfficiencyInput struct {
	Anchor     GoalAnchorObservation `json:"anchor"`
	ProbeSNR   float64               `json:"probe_snr"`
	Execution  ExecutionTiming       `json:"execution"`
	Rework     *ReworkFacts          `json:"rework,omitempty"`
	Fanout     *FanoutFacts          `json:"fanout,omitempty"`
	Thresholds *TopologyThresholds   `json:"thresholds,omitempty"`
}

type TopologyScores struct {
	Aggregate float64 `json:"aggregate"`
	Disperse  float64 `json:"disperse"`
	Join      float64 `json:"join"`
	Split     float64 `json:"split"`
}

type TopologyDirective struct {
	Action    string         `json:"action"`
	Intensity float64        `json:"intensity"`
	Scores    TopologyScores `json:"scores"`
	Rationale []string       `json:"rationale"`
}

type EfficiencyBreakdown struct {
	ProgressDelta             float64 `json:"progress_delta"`
	ProgressVelocity          float64 `json:"progress_velocity"`
	ElapsedRatio              float64 `json:"elapsed_ratio"`
	DeviationNorm             float64 `json:"deviation_norm"`
	DeviationPressure         float64 `json:"deviation_pressure"`
	ProbeConfidence           float64 `json:"probe_confidence"`
	ReworkRatio               float64 `json:"rework_ratio"`
	FanoutPressure            float64 `json:"fanout_pressure"`
	CoordinationOverheadRatio float64 `json:"coordination_overhead_ratio"`
}

type EfficiencyAssessment struct {
	RuleGainScore float64             `json:"rule_gain_score"`
	Topology      TopologyDirective   `json:"topology"`
	Breakdown     EfficiencyBreakdown `json:"breakdown"`
}

type GovernanceScope struct {
	Kind string `json:"kind"`
	Key  string `json:"key,omitempty"`
}

type TopologySignalCounts struct {
	Aggregate uint64 `json:"aggregate"`
	Disperse  uint64 `json:"disperse"`
	Join      uint64 `json:"join"`
	Split     uint64 `json:"split"`
}

type LatestEvaluationSnapshot struct {
	EvalSeq        uint64   `json:"eval_seq"`
	PodID          string   `json:"pod_id"`
	StepEffective  bool     `json:"step_effective"`
	ProbeQuality   float64  `json:"probe_quality"`
	DeviationNorm  float64  `json:"deviation_norm"`
	RadiusBound    float64  `json:"radius_bound"`
	Regime         string   `json:"regime"`
	TopologyAction string   `json:"topology_action,omitempty"`
	RuleGainScore  *float64 `json:"rule_gain_score,omitempty"`
}

type AnchorEvaluationSnapshot struct {
	AnchorID             string                    `json:"anchor_id"`
	SettlementKey        string                    `json:"settlement_key"`
	EvalSeq              uint64                    `json:"eval_seq"`
	LastProgress         float64                   `json:"last_progress"`
	DeviationNorm        float64                   `json:"deviation_norm"`
	RadiusBound          float64                   `json:"radius_bound"`
	DeviationPressure    float64                   `json:"deviation_pressure"`
	StableStreak         uint32                    `json:"stable_streak"`
	IneffectiveStreak    uint32                    `json:"ineffective_streak"`
	LatestEvaluation     *LatestEvaluationSnapshot `json:"latest_evaluation,omitempty"`
	TopologySignalCounts TopologySignalCounts      `json:"topology_signal_counts"`
}

type RuleGainSnapshot struct {
	RuleID              string          `json:"rule_id"`
	Scope               GovernanceScope `json:"scope"`
	State               string          `json:"state"`
	Pinned              bool            `json:"pinned"`
	GainEMA             float64         `json:"gain_ema"`
	Activations         uint32          `json:"activations"`
	PositiveSettlements uint32          `json:"positive_settlements"`
}

type ProbeSNRSnapshot struct {
	ProbeID     string          `json:"probe_id"`
	Scope       GovernanceScope `json:"scope"`
	State       string          `json:"state"`
	Pinned      bool            `json:"pinned"`
	Kind        json.RawMessage `json:"kind"`
	Weight      float64         `json:"weight"`
	SNRScore    float64         `json:"snr_score"`
	SampleCount uint64          `json:"sample_count"`
}

type SnapshotTotals struct {
	Anchors     uint64 `json:"anchors"`
	Evaluations uint64 `json:"evaluations"`
	Rules       uint64 `json:"rules"`
	Probes      uint64 `json:"probes"`
}

type EvaluationSnapshot struct {
	Schema               string                     `json:"schema"`
	Engine               string                     `json:"engine"`
	Version              string                     `json:"version"`
	Anchors              []AnchorEvaluationSnapshot `json:"anchors"`
	RuleGains            []RuleGainSnapshot         `json:"rule_gains"`
	ProbeSNRs            []ProbeSNRSnapshot         `json:"probe_snrs"`
	TopologySignalCounts TopologySignalCounts       `json:"topology_signal_counts"`
	Totals               SnapshotTotals             `json:"totals"`
}

func Binary() string {
	if v := strings.TrimSpace(os.Getenv("NOMOSICA_BIN")); v != "" {
		return v
	}
	return "nomosica"
}

func NewClient(cfg Config) (*Client, error) {
	if !filepath.IsAbs(cfg.Database) {
		return nil, ErrConfiguration
	}
	if strings.TrimSpace(cfg.Binary) == "" {
		cfg.Binary = Binary()
	}
	cmd := exec.Command(cfg.Binary, "serve", "--db", cfg.Database)
	cmd.Env = append(os.Environ(), cfg.ExtraEnv...)

	stdin, err := cmd.StdinPipe()
	if err != nil {
		return nil, ErrStart
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		_ = stdin.Close()
		return nil, ErrStart
	}
	if err := cmd.Start(); err != nil {
		_ = stdin.Close()
		_ = stdout.Close()
		return nil, ErrStart
	}

	sc := bufio.NewScanner(stdout)
	sc.Buffer(make([]byte, 64*1024), 8*1024*1024)

	gate := make(chan struct{}, 1)
	gate <- struct{}{}
	return &Client{
		config:  cfg,
		gate:    gate,
		closed:  make(chan struct{}),
		cmd:     cmd,
		stdin:   stdin,
		stdout:  stdout,
		scanner: sc,
	}, nil
}

func (c *Client) Close() error {
	var closeErr error
	c.closeOnce.Do(func() {
		close(c.closed)
		_ = c.stdin.Close()
		_ = c.stdout.Close()
		if c.cmd != nil && c.cmd.Process != nil {
			_ = c.cmd.Wait()
		}
	})
	return closeErr
}

func (c *Client) call(ctx context.Context, op string, payload any, out any) error {
	select {
	case <-c.closed:
		return ErrClosed
	case <-ctx.Done():
		return ctx.Err()
	case <-c.gate:
	}
	defer func() { c.gate <- struct{}{} }()

	select {
	case <-c.closed:
		return ErrClosed
	default:
	}

	c.seq++
	req := requestEnvelope{
		Protocol: Protocol,
		ID:       c.seq,
		Op:       op,
		Payload:  payload,
	}
	raw, err := json.Marshal(req)
	if err != nil {
		return err
	}
	raw = append(raw, '\n')
	if _, err := c.stdin.Write(raw); err != nil {
		return ErrTransport
	}
	if !c.scanner.Scan() {
		return ErrTransport
	}
	var resp responseEnvelope
	if err := json.Unmarshal(c.scanner.Bytes(), &resp); err != nil {
		return ErrProtocol
	}
	if resp.Protocol != Protocol || resp.ID != req.ID {
		return ErrProtocol
	}
	if !resp.OK {
		if resp.Error != nil {
			return resp.Error
		}
		return ErrProtocol
	}
	if out != nil && len(resp.Result) > 0 {
		return json.Unmarshal(resp.Result, out)
	}
	return nil
}

func (c *Client) BindAnchor(ctx context.Context, req BindAnchorRequest) (AnchorRecord, error) {
	var out AnchorRecord
	err := c.call(ctx, "bind_anchor", req, &out)
	return out, err
}

func (c *Client) CompileBundle(ctx context.Context, anchorID, podID string) (PodGovernanceBundle, error) {
	var out PodGovernanceBundle
	err := c.call(ctx, "compile_bundle", map[string]string{
		"anchor_id": anchorID,
		"pod_id":    podID,
	}, &out)
	return out, err
}

func (c *Client) EvaluateTurn(ctx context.Context, anchorID string, facts TurnFacts) (EvaluationReport, error) {
	var out EvaluationReport
	err := c.call(ctx, "evaluate_turn", map[string]any{
		"anchor_id": anchorID,
		"facts":     facts,
	}, &out)
	return out, err
}

func (c *Client) EvaluateEfficiency(ctx context.Context, input EfficiencyInput) (EfficiencyAssessment, error) {
	var out EfficiencyAssessment
	err := c.call(ctx, "evaluate_efficiency", input, &out)
	return out, err
}

func (c *Client) EvaluationSnapshot(ctx context.Context) (EvaluationSnapshot, error) {
	var out EvaluationSnapshot
	err := c.call(ctx, "evaluation_snapshot", map[string]any{}, &out)
	return out, err
}

func (c *Client) ApplyRuleOp(ctx context.Context, ruleID, op string) error {
	return c.call(ctx, "apply_rule_op", map[string]string{
		"item_id": ruleID,
		"op":      op,
	}, nil)
}

func (c *Client) ConfirmPromotion(ctx context.Context, proposalID string, pinFloor bool) error {
	return c.call(ctx, "confirm_promotion", map[string]any{
		"proposal_id": proposalID,
		"pin_floor":   pinFloor,
	}, nil)
}
