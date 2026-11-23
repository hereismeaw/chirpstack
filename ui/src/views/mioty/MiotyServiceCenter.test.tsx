import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router";
import { Timestamp } from "google-protobuf/google/protobuf/timestamp_pb";

import { Tenant } from "@chirpstack/chirpstack-api-grpc-web/api/tenant_pb";
import {
  GetMiotyServiceCenterResponse,
  MiotyBaseStationSession,
} from "@chirpstack/chirpstack-api-grpc-web/api/gateway_pb";
import type { GetMiotyServiceCenterRequest } from "@chirpstack/chirpstack-api-grpc-web/api/gateway_pb";

const mocks = vi.hoisted(() => ({
  getMiotyServiceCenter: vi.fn(),
}));

vi.mock("../../stores/GatewayStore", () => ({
  default: { getMiotyServiceCenter: mocks.getMiotyServiceCenter },
}));

import MiotyServiceCenter, { REFRESH_MS } from "./MiotyServiceCenter";

const TENANT_ID = "52f14cd4-c6f1-4fbd-8f87-4025e1d49242";

type Callback = (resp: GetMiotyServiceCenterResponse) => void;

function tenant(): Tenant {
  const t = new Tenant();
  t.setId(TENANT_ID);
  t.setName("Acme");
  return t;
}

function session(gatewayId: string, opts: { active: boolean; local?: boolean; pending?: number }) {
  const s = new MiotyBaseStationSession();
  s.setGatewayId(gatewayId);
  s.setName(`Base Station ${gatewayId.slice(-2)}`);
  s.setActive(opts.active);
  s.setHeldByThisInstance(opts.local ?? false);
  s.setPendingDownlinks(opts.pending ?? 0);
  s.setReportedBssciVersion("1.0.0");
  const expires = new Timestamp();
  expires.setSeconds(1_794_420_000);
  s.setLeaseExpiresAt(expires);
  return s;
}

// Response as produced by chirpstack/src/mioty/mod.rs service_center_status.
function response(opts: { enabled?: boolean; listening?: boolean; sessions?: MiotyBaseStationSession[] } = {}) {
  const enabled = opts.enabled ?? true;
  const listening = opts.listening ?? enabled;
  const sessions = opts.sessions ?? [];
  const resp = new GetMiotyServiceCenterResponse();
  resp.setEnabled(enabled);
  resp.setListening(listening);
  resp.setServiceCenterEui(enabled ? "0102030405060708" : "");
  resp.setListenerPort(listening ? 5000 : 0);
  resp.setBssciVersion("1.0.0");
  resp.setIdleTimeoutSecs(180);
  resp.setMaxFrameSize(1_048_576);
  resp.setSessionLeaseSecs(60);
  resp.setBaseStationCount(3);
  resp.setActiveSessionCount(sessions.filter(s => s.getActive()).length);
  resp.setEndPointCount(7);
  resp.setAttachedEndPointCount(5);
  resp.setDisabledEndPointCount(2);
  resp.setClassZEndPointCount(1);
  resp.setPendingDownlinkCount(sessions.reduce((sum, s) => sum + s.getPendingDownlinks(), 0));
  resp.setSessionsList(sessions);
  return resp;
}

function renderPage() {
  return render(
    <MemoryRouter>
      <MiotyServiceCenter tenant={tenant()} />
    </MemoryRouter>,
  );
}

function answer(resp: GetMiotyServiceCenterResponse, call = mocks.getMiotyServiceCenter.mock.calls.length - 1) {
  const callback = mocks.getMiotyServiceCenter.mock.calls[call][1] as Callback;
  act(() => callback(resp));
}

function fail(call = mocks.getMiotyServiceCenter.mock.calls.length - 1) {
  const errorFunc = mocks.getMiotyServiceCenter.mock.calls[call][2] as () => void;
  act(() => errorFunc());
}

describe("mioty Service Center status", () => {
  beforeEach(() => {
    mocks.getMiotyServiceCenter.mockReset();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("requests the status of the selected tenant and shows listener facts and sessions", () => {
    renderPage();
    expect(mocks.getMiotyServiceCenter).toHaveBeenCalledTimes(1);
    const req = mocks.getMiotyServiceCenter.mock.calls[0][0] as GetMiotyServiceCenterRequest;
    expect(req.getTenantId()).toBe(TENANT_ID);

    answer(
      response({
        sessions: [
          session("0202020202020201", { active: true, local: true, pending: 1 }),
          session("0202020202020202", { active: true }),
          session("0202020202020203", { active: false }),
        ],
      }),
    );

    expect(screen.getByText("Listening")).toBeInTheDocument();
    expect(screen.getByText("0102030405060708")).toBeInTheDocument();
    expect(screen.getByText("5000")).toBeInTheDocument();
    expect(screen.getByText("60 s")).toBeInTheDocument();
    expect(screen.getByText("/ 3")).toBeInTheDocument();
    expect(screen.getByText("/ 7")).toBeInTheDocument();

    const local = screen.getByRole("link", { name: "Base Station 01" }).closest("tr") as HTMLElement;
    expect(screen.getByRole("link", { name: "Base Station 01" })).toHaveAttribute(
      "href",
      `/tenants/${TENANT_ID}/gateways/0202020202020201`,
    );
    expect(within(local).getByText("Active")).toBeInTheDocument();
    expect(within(local).getByText("This server instance")).toBeInTheDocument();

    const remote = screen.getByRole("link", { name: "Base Station 02" }).closest("tr") as HTMLElement;
    expect(within(remote).getByText("Another server instance")).toBeInTheDocument();

    // An expired lease is never presented as a connection.
    const lost = screen.getByRole("link", { name: "Base Station 03" }).closest("tr") as HTMLElement;
    expect(within(lost).getByText("Lease expired")).toBeInTheDocument();
    expect(within(lost).getByText("No owner")).toBeInTheDocument();
    expect(screen.getByText("1 session has an expired lease")).toBeInTheDocument();
  });

  it("states that a disabled backend cannot accept Base Stations without hiding inventory counts", () => {
    renderPage();
    answer(response({ enabled: false }));

    expect(screen.getByText("The native mioty backend is disabled on this server instance")).toBeInTheDocument();
    expect(screen.getByText("Disabled in server configuration")).toBeInTheDocument();
    expect(screen.getByText("Not configured")).toBeInTheDocument();
    expect(screen.getByText("Not listening")).toBeInTheDocument();
    expect(screen.queryByText("Listening")).not.toBeInTheDocument();
    expect(screen.getByText("/ 7")).toBeInTheDocument();
    expect(screen.getByText("No Base Station of this tenant is connected")).toBeInTheDocument();
  });

  it("reports an enabled backend whose listener stopped accepting", () => {
    renderPage();
    answer(response({ enabled: true, listening: false }));

    expect(
      screen.getByText("The BSSCI listener of this server instance is not accepting connections"),
    ).toBeInTheDocument();
    expect(screen.getByText("Enabled, but not accepting connections")).toBeInTheDocument();
  });

  it("refreshes periodically, pauses after a failure and resumes on request", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    renderPage();
    answer(response());
    expect(mocks.getMiotyServiceCenter).toHaveBeenCalledTimes(1);

    act(() => {
      vi.advanceTimersByTime(REFRESH_MS);
    });
    expect(mocks.getMiotyServiceCenter).toHaveBeenCalledTimes(2);

    fail();
    expect(screen.getByText("The Service Center status could not be loaded")).toBeInTheDocument();
    // The last successful status stays visible; no further automatic requests.
    expect(screen.getByText("Listening")).toBeInTheDocument();
    act(() => {
      vi.advanceTimersByTime(REFRESH_MS * 3);
    });
    expect(mocks.getMiotyServiceCenter).toHaveBeenCalledTimes(2);

    // The accessible name also contains the fading loading icon of the last request.
    await user.click(screen.getByRole("button", { name: /Refresh/ }));
    expect(mocks.getMiotyServiceCenter).toHaveBeenCalledTimes(3);
    answer(response());
    expect(screen.queryByText("The Service Center status could not be loaded")).not.toBeInTheDocument();
  });

  it("stops refreshing after the page is left", () => {
    vi.useFakeTimers();
    const view = renderPage();
    answer(response());
    view.unmount();
    act(() => {
      vi.advanceTimersByTime(REFRESH_MS * 2);
    });
    expect(mocks.getMiotyServiceCenter).toHaveBeenCalledTimes(1);
  });
});
