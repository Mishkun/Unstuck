import { expect, test } from "bun:test"
import type { OpenCodeClient } from "@opencode/client"
import { readSenderStatus } from "../../src/inbox/sender-status"

test("status uses the sender's host and directory; an incomplete read never implies idle", async () => {
  const sessionID = "ses_sender"
  const checkLocation = ({location}: {location:{directory:string}}) => expect(location.directory).toBe("/sender")
  let running = false, permission = false, formUnavailable = false, jobOwner = "ses_other"
  const client = {
    session: {get: async () => ({id:sessionID, location:{directory:"/sender"}}),
      active: async () => running ? {[sessionID]:{type:"running"}} : {}},
    form: {list: async (scope: {location:{directory:string}}) => {
      checkLocation(scope)
      if (formUnavailable) throw Error("offline")
      return {data:[{sessionID:"ses_other"}]}
    }},
    permission: {request:{list: async (scope: {location:{directory:string}}) => {
      checkLocation(scope)
      return {data:permission ? [{sessionID}] : []}
    }}},
    experimental: {job:{list:async () => [{sessionID:jobOwner, status:"running"}]}},
  } as unknown as OpenCodeClient
  const status = () => readSenderStatus(client, sessionID)
  expect(await status()).toBe("idle")
  jobOwner = sessionID
  expect(await status()).toBe("working")
  jobOwner = "ses_other"; running = true
  expect(await status()).toBe("working")
  permission = true
  expect(await status()).toBe("waiting")
  formUnavailable = true
  expect(await status()).toBe("waiting")
  permission = false; running = false
  expect(await status()).toBe("unknown")
  expect(await readSenderStatus(client, "ses_deleted")).toBe("unknown")
})
