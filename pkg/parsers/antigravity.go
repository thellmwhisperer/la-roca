package parsers

import (
	"cmp"
	"encoding/json"
	"path/filepath"
	"strings"
)

type antigravityStep struct {
	Type         string `json:"type"`
	Content      string `json:"content"`
	Thinking     string `json:"thinking"`
	Model        string `json:"model"`
	InputTokens  *int   `json:"input_tokens"`
	OutputTokens *int   `json:"output_tokens"`
	CreatedAt    string `json:"created_at"`
	ToolCalls    []struct {
		Name string          `json:"name"`
		Args json.RawMessage `json:"args"`
	} `json:"tool_calls"`
}

func detectAntigravity(file File) bool {
	kind := stringField(firstObject(file.Content), "type")
	logs := filepath.Dir(file.Meta.Path)
	return sourceIs(file.Meta, "antigravity") && filepath.Base(logs) == "logs" &&
		filepath.Base(filepath.Dir(logs)) == ".system_generated" &&
		(kind == "USER_INPUT" || kind == "PLANNER_RESPONSE" || kind == "GENERIC" || kind == "SYSTEM_MESSAGE")
}

// AntigravityStartsTurn reports whether a transcript tail can be parsed
// without any response steps belonging to the preceding turn.
func AntigravityStartsTurn(content []byte) bool {
	return stringField(firstObject(content), "type") == "USER_INPUT"
}

func parseAntigravity(content []byte, meta FileMeta) (Records, error) {
	conversation := filepath.Base(filepath.Dir(filepath.Dir(filepath.Dir(meta.Path))))
	session := Session{
		ID: "antigravity:" + conversation, SourceAgent: "antigravity",
		ExchangeNumbersAuthoritative: true,
	}
	var current *Exchange
	var answers []string
	var usage UsageTally
	finish := func() {
		if current == nil {
			return
		}
		current.AgentText = strings.Join(answers, "\n")
		current.Provenance = usage.Provenance(current.Provenance.Model, "")
		current.LatencyMS = latency(current.HumanTimestamp, current.AgentTimestamp)
		session.Exchanges = append(session.Exchanges, *current)
	}
	discards, _ := eachJSONLine(content, func(_ int, raw string) error {
		var step antigravityStep
		if err := json.Unmarshal([]byte(raw), &step); err != nil {
			return err
		}
		switch {
		case step.Type == "USER_INPUT":
			finish()
			request := step.Content
			if _, body, ok := strings.Cut(request, "<USER_REQUEST>"); ok {
				request, _, _ = strings.Cut(body, "</USER_REQUEST>")
			}
			current = &Exchange{
				Number:         meta.ExchangeNumberOffset + len(session.Exchanges) + 1,
				HumanText:      strings.TrimSpace(request),
				HumanTimestamp: step.CreatedAt,
			}
			answers, usage = nil, UsageTally{}
		case step.Type == "PLANNER_RESPONSE" && current != nil:
			if answer := strings.TrimSpace(step.Content); answer != "" {
				answers = append(answers, answer)
			}
			current.AgentTimestamp = lastInstant(current.AgentTimestamp, step.CreatedAt)
			current.Provenance.Model = cmp.Or(step.Model, current.Provenance.Model)
			if step.InputTokens != nil {
				usage.AddInputTokens(*step.InputTokens)
			}
			if step.OutputTokens != nil {
				usage.AddOutputTokens(*step.OutputTokens)
			}
			if thinking := strings.TrimSpace(step.Thinking); thinking != "" {
				current.Thinking = append(current.Thinking, Thinking{Text: thinking, WordCount: wordCount(thinking)})
			}
			for _, call := range step.ToolCalls {
				current.Tools = append(current.Tools, ToolUse{
					Name: call.Name, ParamsSummary: paramsSummary(json.RawMessage(rawText(call.Args))),
				})
			}
		}
		return nil
	})
	finish()
	total := float64(meta.ExchangeNumberOffset + len(session.Exchanges))
	for i := range session.Exchanges {
		exchange := &session.Exchanges[i]
		for j := range exchange.Thinking {
			exchange.Thinking[j].Position = float64(exchange.Number) / total
		}
	}
	session.StartedAt, session.EndedAt, session.DurationMinutes = span(session.Exchanges)
	return Records{Sessions: []Session{session}, Discards: discards}, nil
}
