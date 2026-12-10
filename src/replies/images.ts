import { z } from "zod"

// Keep the complete JSON request below the SSH transport's 4 MiB limit.
export const MAX_IMAGE_BYTES = 2_097_152
export const MAX_REPLY_IMAGES = 4
export const IMAGE_CAPABILITIES = { version: 2, maxImages: MAX_REPLY_IMAGES, maxBytes: MAX_IMAGE_BYTES } as const
export const ATTACHMENT_ANCHOR = "\uFFFC"
export class ImageRepliesUnavailable extends Error {
  constructor() { super("Image replies unavailable on this source. Update its Inbox plugin before saving or sending images.") }
}
export const imageSchema = z.strictObject({
  id: z.string().min(1).max(128).refine(id => !!id.trim()).optional(),
  name: z.string().min(1).max(240).regex(/^[^/\\\x00-\x1f\x7f]+$/),
  mime: z.enum(["image/png", "image/jpeg", "image/webp"]),
  data: z.string().min(1).max(Math.ceil(MAX_IMAGE_BYTES / 3) * 4),
})
export type ReplyImage = z.infer<typeof imageSchema>
export const imageMetadataSchema = imageSchema.omit({ data: true }).extend({ size: z.number().int().positive().max(MAX_IMAGE_BYTES).optional() })

export function imageMetadata({ id, name, mime, data }: ReplyImage) {
  return { name, mime, ...(id === undefined ? {} : { id, size: Buffer.byteLength(data, "base64") }) }
}

export function imageBytes(image: ReplyImage) {
  const parsed = imageSchema.parse(image)
  const bytes = Buffer.from(parsed.data, "base64")
  if (!bytes.length || bytes.length > MAX_IMAGE_BYTES || bytes.toString("base64") !== parsed.data)
    throw Error("Image must be canonical base64 and at most 2 MiB")
  const valid = parsed.mime === "image/png"
    ? bytes.length >= 24 && bytes.subarray(0, 8).equals(Buffer.from("89504e470d0a1a0a", "hex"))
    : parsed.mime === "image/jpeg"
      ? bytes.length >= 4 && bytes[0] === 255 && bytes[1] === 216 && bytes[2] === 255
      : bytes.length >= 12 && bytes.toString("ascii", 0, 4) === "RIFF" && bytes.toString("ascii", 8, 12) === "WEBP"
  if (!valid) throw Error("Image bytes do not match PNG, JPEG or WebP format")
  return bytes
}

export function validateImages(images: readonly ReplyImage[] = []) {
  if (images.length > MAX_REPLY_IMAGES) throw Error("Attach at most 4 images")
  let total = 0
  for (const image of images) total += imageBytes(image).length
  if (total > MAX_IMAGE_BYTES) throw Error("Attached images must total at most 2 MiB")
}

// Old snapshots used a trailing list without IDs. Inline snapshots pair each
// anchor with a distinct ID in encounter order, even when names/bytes coincide.
export function orderedReplyText(text: string, images: readonly ReplyImage[] = []) {
  validateImages(images)
  const anchors = text.split(ATTACHMENT_ANCHOR).length - 1
  const ids = images.flatMap(image => image.id === undefined ? [] : [image.id])
  if (!anchors && !ids.length) return text
  if (anchors !== images.length || ids.length !== images.length || new Set(ids).size !== ids.length)
    throw Error("Match each inline attachment to a unique image ID")
  let index = 0
  return text.replaceAll(ATTACHMENT_ANCHOR, () => `[attachment ${index + 1}: ${images[index++]!.name}]`)
}
export const imagesSchema = z.array(imageSchema).max(MAX_REPLY_IMAGES).superRefine((images, ctx) => {
  try { validateImages(images) }
  catch { ctx.addIssue({ code: "custom", message: "Use PNG, JPEG or WebP images, at most 4 and 2 MiB total" }) }
})

export function imageFiles(images: readonly ReplyImage[]) {
  validateImages(images)
  return images.map(image => ({
    uri: `data:${image.mime};base64,${image.data}`, name: image.name,
    source: { type: "inline" as const }, description: undefined, mention: undefined,
  }))
}
