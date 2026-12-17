import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router";
import { Timestamp } from "google-protobuf/google/protobuf/timestamp_pb";

import {
  ListRelayGatewayEventsResponse,
  RelayGatewayEvent,
  RelayGatewayEventKind,
  RelayGatewayMeshHop,
  RelayGatewayMeshState,
} from "@chirpstack/chirpstack-api-grpc-web/api/gateway_pb";
import type {
  ListRelayGatewayEventsRequest,
  SendRelayGatewayCommandRequest,
} from "@chirpstack/chirpstack-api-grpc-web/api/gateway_pb";

const mocks = vi.hoisted(() => ({
  listRelayGatewayEvents: vi.fn(),
  sendRelayGatewayCommand: vi.fn(),
}));

vi.mock("../../../stores/GatewayStore", () => ({
  default: {
    listRelayGatewayEvents: mocks.listRelayGatewayEvents,
    sendRelayGatewayCommand: mocks.sendRelayGatewayCommand,
  },
}));

import RelayGatewayMesh, { parseHexPayload } from "./RelayGatewayMesh";

function meshState(): RelayGatewayMeshState {
  const hop = new RelayGatewayMeshHop();
  hop.setRelayId("05060708");
  hop.setRssi(-101);
  hop.setSnr(4);
  const s = new RelayGatewayMeshState();
  s.setBorderGatewayId("0102030405060708");
  s.setTime(Timestamp.fromDate(new Date(1_700_000_000_000)));
  s.setRelayPathList([hop]);
  return s;
}

function events(): ListRelayGatewayEventsResponse {
  const e = new RelayGatewayEvent();
  e.setKind(RelayGatewayEventKind.PROPRIETARY);
  e.setType(130);
  e.setPayload(new TextEncoder().encode("ok"));
  e.setBorderGatewayId("0102030405060708");
  const resp = new ListRelayGatewayEventsResponse();
  resp.setResultList([e]);
  return resp;
}

function renderMesh(state?: RelayGatewayMeshState, isGatewayAdmin = true) {
  return render(
    <MemoryRouter>
      <RelayGatewayMesh
        tenantId="tenant"
        relayId="01020304"
        meshState={state}
        isGatewayAdmin={isGatewayAdmin}
        onRefresh={() => {}}
      />
    </MemoryRouter>,
  );
}

describe("parseHexPayload", () => {
  it("accepts hex and spaces, rejects invalid or too long", () => {
    expect(parseHexPayload("01 02ff")).toEqual(new Uint8Array([1, 2, 255]));
    expect(parseHexPayload("")).toEqual(new Uint8Array([]));
    expect(parseHexPayload("0")).toBeUndefined();
    expect(parseHexPayload("zz")).toBeUndefined();
    expect(parseHexPayload("00".repeat(256))).toBeUndefined();
  });
});

describe("RelayGatewayMesh", () => {
  beforeEach(() => {
    mocks.listRelayGatewayEvents.mockReset();
    mocks.sendRelayGatewayCommand.mockReset();
    mocks.listRelayGatewayEvents.mockImplementation(
      (_req: ListRelayGatewayEventsRequest, cb: (r: ListRelayGatewayEventsResponse) => void) => cb(events()),
    );
  });

  it("shows the path and events", async () => {
    renderMesh(meshState());

    expect(screen.getByText("05060708")).toBeTruthy();
    expect(screen.getByText("-101 dBm")).toBeTruthy();
    expect(screen.getByText("0102030405060708 (border gateway)")).toBeTruthy();
    // Proprietary event payload as hex and text.
    await waitFor(() => expect(screen.getByText("6f6b")).toBeTruthy());
    expect(screen.getByText("ok")).toBeTruthy();
  });

  it("explains a missing heartbeat and disables commands", () => {
    renderMesh(undefined);

    expect(screen.getByText(/No heartbeat received yet/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Send" }).hasAttribute("disabled")).toBe(true);
  });

  it("sends a command", async () => {
    const user = userEvent.setup();
    mocks.sendRelayGatewayCommand.mockImplementation((_req: SendRelayGatewayCommandRequest, cb: () => void) => cb());
    renderMesh(meshState());

    await user.type(screen.getByPlaceholderText("010203"), "0a0b");
    await user.click(screen.getByRole("button", { name: "Send" }));

    await waitFor(() => expect(mocks.sendRelayGatewayCommand).toHaveBeenCalledTimes(1));
    const req = mocks.sendRelayGatewayCommand.mock.calls[0][0] as SendRelayGatewayCommandRequest;
    expect(req.getRelayId()).toBe("01020304");
    expect(req.getCommandType()).toBe(128);
    expect(req.getPayload_asU8()).toEqual(new Uint8Array([10, 11]));
  });
});
