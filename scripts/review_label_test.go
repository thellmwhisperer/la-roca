package scripts_test

import (
	"os/exec"
	"testing"
)

func TestReviewLabelBlocksReviewRequired(t *testing.T) {
	for labels, blocked := range map[string]bool{
		"":                              false,
		"review-completed":              false,
		"review-required":               true,
		"risk-reviewed,review-required": true,
		"not-review-required":           false,
	} {
		err := exec.Command("sh", "review-label.sh", labels).Run()
		if (err != nil) != blocked {
			t.Errorf("labels %q: err = %v, want blocked = %v", labels, err, blocked)
		}
	}
}
