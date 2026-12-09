// Contract: the external tool (MCP) commands are called from api.ts with the
// argument names their Rust signatures declare (see ./contract.ts).
import { describe } from 'vitest';
import { itMatchesRustArguments } from './contract';

describe('api.ts ↔ Rust: external tool commands', () => {
  itMatchesRustArguments(['mcp.rs']);
});
