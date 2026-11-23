import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router";

import { Tenant } from "@chirpstack/chirpstack-api-grpc-web/api/tenant_pb";
import { GatewayType, ListGatewaysResponse } from "@chirpstack/chirpstack-api-grpc-web/api/gateway_pb";
import type { ListGatewaysRequest } from "@chirpstack/chirpstack-api-grpc-web/api/gateway_pb";
import { DeviceType } from "@chirpstack/chirpstack-api-grpc-web/api/device_pb";
import {
  GetDevicesSummaryResponse,
  GetGatewaysSummaryResponse,
} from "@chirpstack/chirpstack-api-grpc-web/api/internal_pb";
import type {
  GetDevicesSummaryRequest,
  GetGatewaysSummaryRequest,
} from "@chirpstack/chirpstack-api-grpc-web/api/internal_pb";
import { ListApplicationsResponse } from "@chirpstack/chirpstack-api-grpc-web/api/application_pb";

const mocks = vi.hoisted(() => ({
  getGatewaysSummary: vi.fn(),
  getDevicesSummary: vi.fn(),
  listGateways: vi.fn(),
  listApplications: vi.fn(),
}));

vi.mock("../../stores/InternalStore", () => ({
  default: { getGatewaysSummary: mocks.getGatewaysSummary, getDevicesSummary: mocks.getDevicesSummary },
}));
vi.mock("../../stores/GatewayStore", () => ({ default: { list: mocks.listGateways } }));
vi.mock("../../stores/ApplicationStore", () => ({ default: { list: mocks.listApplications } }));
vi.mock("../../components/DeviceCount", () => ({ fetchDeviceCount: vi.fn() }));

import NetworkHealth, { BASE_STATION_LIMIT } from "./NetworkHealth";

const TENANT_ID = "52f14cd4-c6f1-4fbd-8f87-4025e1d49242";

function tenant() {
  const t = new Tenant();
  t.setId(TENANT_ID);
  t.setName("Acme");
  return t;
}

function gatewaySummary(online: number, offline: number, neverSeen: number) {
  const r = new GetGatewaysSummaryResponse();
  r.setOnlineCount(online);
  r.setOfflineCount(offline);
  r.setNeverSeenCount(neverSeen);
  return r;
}

function deviceSummary(active: number, inactive: number, neverSeen: number) {
  const r = new GetDevicesSummaryResponse();
  r.setActiveCount(active);
  r.setInactiveCount(inactive);
  r.setNeverSeenCount(neverSeen);
  return r;
}

describe("Network health", () => {
  beforeEach(() => {
    for (const fn of Object.values(mocks)) {
      fn.mockReset();
    }
  });

  it("uses server-side summaries per technology instead of client-side tallies", () => {
    render(
      <MemoryRouter>
        <NetworkHealth tenant={tenant()} />
      </MemoryRouter>,
    );

    // Gateways: one summary request per technology, answered by the server.
    const gwCalls = mocks.getGatewaysSummary.mock.calls;
    expect(gwCalls).toHaveLength(2);
    const byType = new Map(
      gwCalls.map(([req, cb]) => [(req as GetGatewaysSummaryRequest).getGatewayType(), cb as (r: unknown) => void]),
    );
    for (const [req] of gwCalls) {
      expect((req as GetGatewaysSummaryRequest).getTenantId()).toBe(TENANT_ID);
      expect((req as GetGatewaysSummaryRequest).hasGatewayType()).toBe(true);
    }
    act(() => byType.get(GatewayType.LORAWAN)!(gatewaySummary(4000, 12, 3)));
    act(() => byType.get(GatewayType.MIOTY)!(gatewaySummary(2, 1, 0)));

    // Devices: totals per technology (plus the unfiltered activity summary).
    const devCalls = mocks.getDevicesSummary.mock.calls;
    expect(devCalls).toHaveLength(3);
    for (const [req, cb] of devCalls) {
      const r = req as GetDevicesSummaryRequest;
      expect(r.getTenantId()).toBe(TENANT_ID);
      const reply = cb as (r: unknown) => void;
      if (!r.hasDeviceType()) {
        act(() => reply(deviceSummary(9, 9, 9)));
      } else if (r.getDeviceType() === DeviceType.LORAWAN_DEVICE) {
        act(() => reply(deviceSummary(150_000, 20, 5)));
      } else {
        act(() => reply(deviceSummary(7, 0, 1)));
      }
    }

    // The Base Station table lists only mioty gateways, with a bounded request.
    const listReq = mocks.listGateways.mock.calls[0][0] as ListGatewaysRequest;
    expect(listReq.getGatewayType()).toBe(GatewayType.MIOTY);
    expect(listReq.getLimit()).toBe(BASE_STATION_LIMIT);
    const page = new ListGatewaysResponse();
    page.setTotalCount(BASE_STATION_LIMIT + 5);
    act(() => (mocks.listGateways.mock.calls[0][1] as (r: ListGatewaysResponse) => void)(page));
    act(() =>
      (mocks.listApplications.mock.calls[0][1] as (r: ListApplicationsResponse) => void)(
        new ListApplicationsResponse(),
      ),
    );

    // Counts beyond any list limit are shown exactly.
    const text = document.body.textContent ?? "";
    expect(text).toContain("Online4,000");
    expect(text).toContain("LoRaWAN: 150025");
    expect(text).toContain("mioty: 8");
    expect(
      screen.getByText(
        `Showing the first ${BASE_STATION_LIMIT} of ${BASE_STATION_LIMIT + 5} Base Stations. The state counts above include all of them.`,
      ),
    ).toBeInTheDocument();
  });
});
