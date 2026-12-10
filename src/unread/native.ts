import { scanQuestions, type NativeForms } from "../forms/native"
import { MAX_NATIVE_ITEMS } from "./service"

export async function pendingNativeIDs(api: NativeForms): Promise<string[]> {
  const native = await scanQuestions(api)
  if (native.unavailable.length) throw Error("Native unread counts unavailable")
  const ids = [...new Set(native.rows.map(row => row.id))]
  if (ids.length > MAX_NATIVE_ITEMS) throw Error("Native unread scan exceeds limit")
  return ids
}
