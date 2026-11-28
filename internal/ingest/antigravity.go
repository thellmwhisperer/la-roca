package ingest

import (
	"cmp"
	"context"
	"encoding/json"
	"net/url"
	"os"
	"path/filepath"
	"regexp"
	"strconv"
	"strings"

	"github.com/thellmwhisperer/la-roca/pkg/parsers"
)

var antigravityAnnotationTitle = regexp.MustCompile(`(?:^|[\s{])title:\s*"((?:[^"\\]|\\.)*)"`)

// enrichAntigravitySession reads the title and workspace Antigravity keeps beside
// its transcripts, in the same root. A missing file or row leaves both empty.
func enrichAntigravitySession(ctx context.Context, transcriptPath string, session *parsers.Session) {
	conversation := strings.TrimPrefix(session.ID, "antigravity:")
	root := transcriptPath
	for range 5 {
		root = filepath.Dir(root)
	}
	var summary row
	if path := filepath.Join(root, "conversation_summaries.db"); isFile(path) {
		if db, err := openForeign(path); err == nil {
			rows, err := queryRows(ctx, db, `SELECT title, preview, workspace_uris
				FROM conversation_summaries WHERE conversation_id = ?`, conversation)
			db.Close()
			if err == nil && len(rows) == 1 {
				summary = rows[0]
			}
		}
	}
	var annotated string
	if content, err := os.ReadFile(filepath.Join(root, "annotations", conversation+".pbtxt")); err == nil {
		if match := antigravityAnnotationTitle.FindSubmatch(content); match != nil {
			annotated, _ = strconv.Unquote(`"` + string(match[1]) + `"`)
		}
	}
	session.Title = cmp.Or(strings.TrimSpace(summary.text("title")), strings.TrimSpace(annotated),
		strings.TrimSpace(summary.text("preview")))
	var workspaces []string
	if json.Unmarshal([]byte(summary.text("workspace_uris")), &workspaces) != nil || len(workspaces) == 0 {
		return
	}
	if uri, err := url.Parse(workspaces[0]); err == nil && uri.Scheme == "file" && uri.Path != "" {
		if session.Metadata == nil {
			session.Metadata = map[string]any{}
		}
		session.Metadata["cwd"] = uri.Path
	}
}
