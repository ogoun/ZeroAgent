# ADR 0003. Custom JSON Schema subset for tool arguments

[Documentation](../../README.md) · **English** · [Русский](../../adr/0003-own-json-schema-subset.md)

- Status: accepted (R1-A, 2026-11-09). Source: decision of plan D5, `docs/plans/2026-11-09-r1a-models.md`.
- Requirements: MDL-005 (validation and type coercion steps), table 3.4 of part 02 of the specification. Deviation from the part 01 stack.

## Context

Tool call normalization (MDL-005) validates arguments against the tool schema and coerces types: string `"5"` to a number if the schema expects `integer`, JSON string to an object, and so on. The part 01 stack names crate `jsonschema`. The agent's tool schemas are simple and written by us. Type coercion requires a custom schema traversal in any case, and no validator does it.

## Decision

Custom subset implementation in `za-llm::normalize::schema`: `type` (including type arrays), `properties`, `required`, `additionalProperties`, `items`, `enum`, `const`, `minimum`/`maximum`, `minLength`/`maxLength`, `minItems`/`maxItems`, `anyOf`/`oneOf`, local `$ref` on `#/$defs/…`, and `#/definitions/…`. Other keywords are ignored with `debug`. Validation and coercion happen in a single traversal.

## Alternatives

- **Crate `jsonschema`.** Full specification, but it pulls in regex engines, URL parsing, and an HTTP resolver for external `$ref`. Type coercion would still require a separate traversal.
- **No schema validation.** Argument errors would surface during tool execution instead of appearing as a clear call error for the model (table 3.4).

## Consequences

- No dependencies. Behavior is deterministic and covered by tests `normalize`.
- `pattern`, `format`, conditional keywords (`if`/`then`), and external `$ref` are not validated. If tool schemas (including MCP in R1-C) start relying on them, extend the subset or revisit the decision.
- The deviation from the part 01 stack is recorded in the journal and here. A specification update will be made together with R1-D.
