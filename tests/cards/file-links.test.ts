import { expect, test } from "bun:test"
import { mkdtemp, mkdir, realpath, rm, symlink, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { identity } from "../../src/federation/aggregate"
import { fileLinks, openMessageFile } from "../../src/media/file-links"

test("inline PDF filename preserves Russian text, spaces, and surrounding punctuation", () => {
  const file = "/Users/example/verification/deck/Example — краткий обзор.pdf"
  const text = `Готово.\nФайл: \`${file}\`. 32 слайда, 16:9.`
  const links = fileLinks(text)
  expect(links).toHaveLength(1)
  expect(links[0]).toMatchObject({label:"Example — краткий обзор.pdf",href:file})
  expect(text.slice(links[0]!.start,links[0]!.end)).toBe(`\`${file}\``)
})

test("document targets keep explicit link labels, ordinary prose and code examples", () => {
  const text = [
    "[Deck](<out/Deck (final).pptx>) and /tmp/notes.md.",
    "[Web](https://example.test/guide.pdf) `cat /tmp/ex.md`",
    "```sh", "open /tmp/sample.pdf", "```",
    "    /tmp/code.pdf",
    '[Guide](file:///tmp/one%20two.pdf#page=3 "Guide title") and `/tmp/100%.pdf`',
    "[remote](file://other/tmp/wrong.pdf) `/tmp/script.command` ![image](/tmp/figure.png)",
  ].join("\n")
  expect(fileLinks(text).map(({label,href}) => [label,href])).toEqual([
    ["Deck","out/Deck (final).pptx"], ["notes.md","/tmp/notes.md"], ["Guide","file:///tmp/one%20two.pdf#page=3"], ["100%.pdf","/tmp/100%.pdf"],
  ])
})

test("open resolves published documents against sender location and respects host and file type", async () => {
  const dir = await mkdtemp(join(tmpdir(),"inbox-link-"))
  try {
    const name="Example — краткий обзор.pdf", file=join(dir,name)
    await writeFile(file,"%PDF-test")
    await writeFile(join(dir,"script.command"),"")
    await symlink(join(dir,"script.command"),join(dir,"disguised.pdf"))
    await mkdir(join(dir,"folder.md"))
    const row={messageID:identity("local","message","im_one"),sessionID:identity("local","session","ses_one"),body:"",
      card:{kind:"fyi" as const,brief:`[Deck](<${name}>) \`${join(dir,"disguised.pdf")}\` \`${join(dir,"folder.md")}\``}}
    const calls:string[]=[]
    const io={directory:async(id:string)=>{expect(id).toBe("ses_one");return dir},open:async(path:string)=>{calls.push(path)}}
    await openMessageFile(row,name,io)
    await openMessageFile({...row,card:{kind:"decision",brief:"Choose a deck.",recommendation:`[Use this deck](<${name}>)`,choices:[]}},name,io)
    const literal = join(dir,"Deck #1%20final.pdf")
    await writeFile(literal,"%PDF-test")
    await openMessageFile({...row,body:`File: \`${literal}\`.`},literal,io)
    await expect(openMessageFile(row,"other.pdf",io)).rejects.toThrow("no longer linked")
    await expect(openMessageFile(row,join(dir,"disguised.pdf"),io)).rejects.toThrow("unsupported")
    await expect(openMessageFile(row,join(dir,"folder.md"),io)).rejects.toThrow("unsupported")
    await expect(openMessageFile({...row,messageID:identity("ssh:home","message","im_one")},name,io)).rejects.toThrow("other host")
    expect(calls).toEqual([await realpath(file),await realpath(file),await realpath(literal)])
  } finally { await rm(dir,{recursive:true,force:true}) }
})
