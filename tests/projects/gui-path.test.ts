import {expect,test} from "bun:test"
import {chmod, mkdir, mkdtemp, rm, writeFile} from "node:fs/promises"
import {tmpdir} from "node:os"
import {join} from "node:path"

test("shell-less GUI launch finds pj and its runtime in ~/.local/bin",async()=>{
  const home=await mkdtemp(join(tmpdir(),"inbox-gui-path-"))
  try {
    const bin=join(home,".local/bin")
    await mkdir(bin,{recursive:true})
    for (const [name,body] of [["pj","exec fixture-node"],["fixture-node",`echo '{"version":1,"ok":true,"data":{"projects":[]}}'`]]) {
      await writeFile(join(bin,name),`#!/bin/sh\n${body}\n`)
      await chmod(join(bin,name),0o700)
    }
    const script=`import {makeProjectSource} from ${JSON.stringify(import.meta.resolve("../../src/projects/source.ts"))};
      const connection={client:{rpc:()=>({projectRoot:async()=>({root:process.env.HOME})})}};
      console.log(await makeProjectSource(async()=>connection).list());`
    const child=Bun.spawn([process.execPath,"-e",script],{env:{HOME:home,PATH:"/usr/bin:/bin"},stdout:"pipe",stderr:"pipe"})
    expect(await child.exited).toBe(0)
    expect((await new Response(child.stdout).text()).trim()).toBe("[]")
  } finally {await rm(home,{recursive:true,force:true})}
})
