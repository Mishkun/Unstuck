import { makePrompt } from "./prompt"

export type Label = "ask" | "result" | "none"
export interface HandoffInput {
  finalText: string
  alreadyPublished?: boolean
  stopped?: boolean
}
export type GenerateText = (prompt: string) => Promise<string>

/** Classify text only. The guard checks delivery and thread coverage separately. */
export async function classify(input: HandoffInput, generateText: GenerateText, rubric?: string): Promise<{ label: Label }> {
  if (input.alreadyPublished || input.stopped || !input.finalText.trim()) return {label: "none"}
  const label = (await generateText(makePrompt(input.finalText, rubric))).trim().toLowerCase()
  if (label !== "ask" && label !== "result" && label !== "none") throw new Error("Invalid idle classification")
  return {label}
}
