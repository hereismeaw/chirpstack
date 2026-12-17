import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router";

import {
  ExportMiotyMasterKeyResponse,
  GetMiotyKeyStatusResponse,
  RotateMiotyDataKeyResponse,
  RotateMiotyMasterKeyResponse,
} from "@chirpstack/chirpstack-api-grpc-web/api/gateway_pb";

type Callback<T> = (resp: T) => void;

const mocks = vi.hoisted(() => ({
  getMiotyKeyStatus: vi.fn<(cb: Callback<GetMiotyKeyStatusResponse>) => void>(),
  rotateMiotyMasterKey: vi.fn<(cb: Callback<RotateMiotyMasterKeyResponse>) => void>(),
  exportMiotyMasterKey: vi.fn<(cb: Callback<ExportMiotyMasterKeyResponse>) => void>(),
  rotateMiotyDataKey: vi.fn<(cb: Callback<RotateMiotyDataKeyResponse>) => void>(),
}));

vi.mock("../../stores/GatewayStore", () => ({ default: mocks }));

import MiotyKeyManagement from "./MiotyKeyManagement";

const KEY = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

function status(enabled: boolean): GetMiotyKeyStatusResponse {
  const s = new GetMiotyKeyStatusResponse();
  s.setEnabled(enabled);
  if (enabled) {
    s.setMasterKeyFile("/etc/chirpstack/mioty-master.key");
    s.setMasterKeyFingerprint("0123456789abcdef");
    s.setActiveDataKeyId(2);
    s.setDataKeyCount(2);
    s.setEndPointCount(5);
    s.setUnencryptedEndPointCount(1);
  }
  return s;
}

function renderPage() {
  return render(
    <MemoryRouter>
      <MiotyKeyManagement />
    </MemoryRouter>,
  );
}

async function confirm(user: ReturnType<typeof userEvent.setup>, button: string) {
  await user.click(screen.getByRole("button", { name: button }));
  const pop = await screen.findByRole("tooltip");
  await user.click(within(pop).getByRole("button", { name: "OK" }));
}

describe("mioty key management", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("warns when the keys are stored unencrypted", () => {
    mocks.getMiotyKeyStatus.mockImplementation(cb => cb(status(false)));
    renderPage();
    expect(screen.getByText("mioty End Point keys are stored unencrypted")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Rotate master key" })).not.toBeInTheDocument();
  });

  it("shows the key state with a grouped fingerprint", () => {
    mocks.getMiotyKeyStatus.mockImplementation(cb => cb(status(true)));
    renderPage();
    expect(screen.getByText("/etc/chirpstack/mioty-master.key")).toBeInTheDocument();
    expect(screen.getByText("0123 4567 89ab cdef")).toBeInTheDocument();
    expect(screen.getByText("Unencrypted End Points")).toBeInTheDocument();
  });

  it("exports the master key only after confirmation", async () => {
    const user = userEvent.setup();
    mocks.getMiotyKeyStatus.mockImplementation(cb => cb(status(true)));
    mocks.exportMiotyMasterKey.mockImplementation(cb => {
      const r = new ExportMiotyMasterKeyResponse();
      r.setMasterKey(KEY);
      r.setMasterKeyFingerprint("0123456789abcdef");
      cb(r);
    });
    renderPage();
    expect(screen.queryByText(KEY)).not.toBeInTheDocument();
    await confirm(user, "Back up master key");
    expect(mocks.exportMiotyMasterKey).toHaveBeenCalledTimes(1);
    expect(await screen.findByText(KEY)).toBeInTheDocument();
  });

  it("rotates the keys and reloads the status", async () => {
    const user = userEvent.setup();
    mocks.getMiotyKeyStatus.mockImplementation(cb => cb(status(true)));
    mocks.rotateMiotyMasterKey.mockImplementation(cb => {
      const r = new RotateMiotyMasterKeyResponse();
      r.setMasterKeyFingerprint("fedcba9876543210");
      r.setBackupFile("/etc/chirpstack/mioty-master.key.bak");
      cb(r);
    });
    mocks.rotateMiotyDataKey.mockImplementation(cb => {
      const r = new RotateMiotyDataKeyResponse();
      r.setDataKeyId(3);
      r.setEndPointCount(5);
      cb(r);
    });
    renderPage();
    await confirm(user, "Rotate master key");
    expect(await screen.findByText(/New master key fedcba9876543210/)).toBeInTheDocument();
    await confirm(user, "Rotate data key");
    expect(await screen.findByText(/Data key 3 is active; 5 End Points re-encrypted/)).toBeInTheDocument();
    expect(mocks.getMiotyKeyStatus).toHaveBeenCalledTimes(3);
  });
});
