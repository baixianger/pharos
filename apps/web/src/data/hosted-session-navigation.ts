import { queryOptions } from "@tanstack/react-query"
import { createHostedMachineReader, readAllOwnerSessions } from "./machine-read"

/** Shared until the deployed Server supports filtered recent lists and lookup. */
export function hostedSessionInventory(
  tenant: string,
  principal: string,
  nodeId: string,
  revision: number
) {
  return queryOptions({
    queryKey: [
      "hosted-session-navigation",
      tenant,
      principal,
      nodeId,
      revision,
    ],
    queryFn: ({ signal }) =>
      readAllOwnerSessions(createHostedMachineReader(tenant, nodeId), signal),
    retry: false,
    staleTime: 30_000,
  })
}
