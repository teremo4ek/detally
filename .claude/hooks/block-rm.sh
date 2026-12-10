#!/bin/bash
# .claude/hooks/block-rm.sh

# Deny the tool call if jq can't read the input.
# A missing command becomes an empty string, so the script makes no decision.
COMMAND=$(jq -er '.tool_input.command // ""') || {
  echo '{"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "deny", "permissionDecisionReason": "Hook could not read its input"}}'
  exit 0
}

if echo "$COMMAND" | grep -q 'rm -rf'; then
  jq -n '{
    hookSpecificOutput: {
      hookEventName: "PreToolUse",
      permissionDecision: "deny",
      permissionDecisionReason: "Destructive command blocked by hook"
    }
  }'
else
  exit 0  # no decision; normal permission flow applies
fi
