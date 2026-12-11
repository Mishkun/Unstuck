import { expect, test } from "bun:test"
import type { Card } from "../src/inbox/model"
import { containsFinal } from "../src/idle/service"

test("structured decisions, bundled questions, checklists and reviews cover only their actual wording", () => {
  const brief = "The test run finished."
  const body = "Review this run?"
  const cards: Card[] = [
    { kind: "decision", brief, recommendation: "Use A", choices: [
      { label: "A", consequence: "Run A" }, { label: "B", consequence: "Run B" },
    ] },
    { kind: "decision", brief, questions: [{ key: "next", title: "Which run is next?" }] },
    { kind: "checklist", brief, steps: [{ id: "verify", label: "Verify" }] },
    { kind: "review", brief, url: "https://example.invalid/review" },
  ]
  for (const card of cards) {
    const row = { card, body }
    expect(containsFinal(row, brief)).toBe(true)
    expect(containsFinal(row, body)).toBe(true)
    expect(containsFinal(row, "Run A passed.")).toBe(false)
    expect(containsFinal(row, "Which run is next?")).toBe("questions" in card)
  }
  expect(containsFinal({ card: { kind: "fyi", brief }, body }, body)).toBe(false)
})
