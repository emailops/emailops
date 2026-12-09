-- The user may let the chat call one external tool without asking each time.
-- Off by default; cleared when the tool is switched off or its text changes.
ALTER TABLE mcp_tools ADD COLUMN always_allow INTEGER NOT NULL DEFAULT 0 CHECK (always_allow IN (0, 1));
