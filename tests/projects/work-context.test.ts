import { expect, test } from "bun:test"
import { mkdir, mkdtemp, rm, symlink, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { readWorkContext } from "../../src/projects/activity"
import { projectWorkContext } from "../../src/projects/work"

async function fixture(markdown: string, area?: string) {
  const root = await mkdtemp(join(tmpdir(), "work-context-"))
  try {
    await mkdir(join(root, "projects/example"), { recursive: true })
    await writeFile(join(root, "projects/example/README.md"), markdown)
    if (area) {
      await mkdir(join(root, "20_Areas/area-testing"), { recursive: true })
      await writeFile(join(root, "20_Areas/area-testing/SKILL.md"), area)
      await symlink("SKILL.md", join(root, "20_Areas/area-testing/linked.md"))
    }
    return await readWorkContext(root, "projects/example", new AbortController().signal)
  } finally {
    await rm(root, { recursive: true, force: true })
  }
}

test.each([
  ["- Goal: Share the reviewed plan.", "- Completion criterion: Both reviewers have approved."],
  ["* **Goal:** Share the reviewed plan.", "+ **Done when**: Both reviewers have approved."],
  ["1. __Цель__: Share the reviewed plan.", "2. **Критерий готовности.** Both reviewers have approved."],
  ["### Цель ###\n\nShare the reviewed plan.", "**Критерий готовности:** Both reviewers have approved."],
  ["## Goal: Share the reviewed plan.", "**Definition of Done.** Both reviewers have approved."],
])("reads written project labels in their Markdown form: %s", async (goal, criterion) => {
  const context = projectWorkContext(await fixture(`# Project\r\n\r\n${goal}\r\n${criterion}\r\n- Owners: Two reviewers.\r\n`))
  expect(context.goal).toEqual({ text: "Share the reviewed plan.", source: "project" })
  expect(context.doneWhen).toBe("Both reviewers have approved.")
  expect(context.fear).toBeUndefined()
})

test("keeps wrapped criteria and stops at adjacent metadata rather than swallowing it", async () => {
  const context = await fixture(`## Goal

Publish the plan and make review progress visible.

- Completion criteria: Publish the plan
  and record the sign-off.

  - Check the link.
- Scope: Next sprint.
`)
  expect(context?.goals).toEqual([{ text: "Publish the plan and make review progress visible.", source: "project" }])
  expect(context?.doneWhen).toBe("Publish the plan\nand record the sign-off.\n\n- Check the link.")
})

test("reads Russian punctuation and text without translating or inferring it", async () => {
  const context = await fixture(`# Пилот

- **Цель** — Проверить новый процесс на пилоте.
- Критерий завершения: Команда согласовала отчёт.
`)
  expect(context?.goals).toEqual([{ text: "Проверить новый процесс на пилоте.", source: "project" }])
  expect(context?.doneWhen).toBe("Команда согласовала отчёт.")
  expect(context?.fears).toEqual([])
})

test("ignores examples, comments, tasks and unlabeled scope", async () => {
  expect(await fixture(`# Project
<!--
## Goal
This is a placeholder.
-->
~~~markdown
- Completion criterion: For illustration only.
## Fear
Not a project fear.
~~~
> - Goal: Quoted from another project.
- Example:
  - Goal: A nested example.
- [ ] Goal: A task.
## Контекст
Some scope written as ordinary prose.
## Результат
Something already shipped.
`)).toBeUndefined()
})

test("reads a field after a long project log and ignores a partially read field", async () => {
  const paragraph = "An example log entry.\n"
  const log = paragraph.repeat(3200)
  expect(Buffer.byteLength(log)).toBeGreaterThan(32 * 1024)
  const prefix = `# Project\n${log}\n- Goal: Share the reviewed plan.\n`
  const padding = " ".repeat(128 * 1024 - Buffer.byteLength(prefix) - 25)
  const context = await fixture(`${prefix}${padding}\n- Completion criterion: This whole line is outside the budget.\n`)
  expect(context?.goals).toEqual([{ text: "Share the reviewed plan.", source: "project" }])
  expect(context?.doneWhen).toBeUndefined()
})

test("a comment marker inside a fence does not hide the rest of the note", async () => {
  const context = await fixture(`# Project
~~~markdown <!--
<!--
- Goal: This is only an example.
~~~
- Goal: This is the actual goal.
`)
  expect(context?.goals).toEqual([{ text: "This is the actual goal.", source: "project" }])
})

test("keeps frontmatter precedence, allowed area provenance, and explicit owner None", async () => {
  const context = await fixture(`---
goal: The metadata goal.
goals: [An alternative.]
areas:
  - "[[20_Areas/area-testing/SKILL.md|Review area]]"
  - "[[20_Areas/area-testing/linked]]"
  - "[[20_Areas/../projects/example/README]]"
---
- Goal: The written goal.
- Страх: A decision slips.
`, `## Fear

The review is missed.
`)
  expect(projectWorkContext(context)).toMatchObject({
    goal: { text: "The metadata goal.", source: "project" },
    goals: [
      { text: "The metadata goal.", source: "project" },
      { text: "The written goal.", source: "project" },
      { text: "An alternative.", source: "project" },
    ],
    fears: [
      { text: "The review is missed.", source: "area · Review area" },
      { text: "A decision slips.", source: "project" },
    ],
  })
  expect(projectWorkContext(context, { goal: null, fear: null })).toMatchObject({
    goal: undefined, fear: undefined, goals: context?.goals, fears: context?.fears,
  })
})
