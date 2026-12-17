import { useCallback, useEffect, useState } from "react";
import { Link } from "react-router";

import { format } from "date-fns";
import { Button, Descriptions, Empty, Form, Input, InputNumber, Space, Table, Tag, Typography } from "antd";
import type { ColumnsType } from "antd/es/table";

import type {
  RelayGatewayMeshState,
  ListRelayGatewayEventsResponse,
} from "@chirpstack/chirpstack-api-grpc-web/api/gateway_pb";
import {
  ListRelayGatewayEventsRequest,
  RelayGatewayEventKind,
  SendRelayGatewayCommandRequest,
} from "@chirpstack/chirpstack-api-grpc-web/api/gateway_pb";

import GatewayStore from "../../../stores/GatewayStore";

interface IProps {
  tenantId: string;
  relayId: string;
  meshState?: RelayGatewayMeshState;
  isGatewayAdmin: boolean;
  onRefresh: () => void;
}

interface EventRow {
  key: number;
  time?: Date;
  kind: RelayGatewayEventKind;
  borderGatewayId: string;
  type: number;
  payload: string;
  hopCount: number;
}

interface CommandForm {
  commandType: number;
  payload: string;
}

// Gateway Mesh: 128 - 255 are proprietary command types, the value length is one byte.
export function parseHexPayload(v: string): Uint8Array | undefined {
  const s = v.replace(/\s+/g, "");
  if (s.length % 2 !== 0 || !/^[0-9a-fA-F]*$/.test(s) || s.length / 2 > 255) {
    return undefined;
  }
  const out = new Uint8Array(s.length / 2);
  for (let i = 0; i < out.length; i++) {
    out[i] = parseInt(s.substring(i * 2, i * 2 + 2), 16);
  }
  return out;
}

function toHex(b: Uint8Array | string): string {
  if (typeof b === "string") {
    // base64 in the text-format of grpc-web
    b = Uint8Array.from(atob(b), c => c.charCodeAt(0));
  }
  return Array.from(b)
    .map(v => v.toString(16).padStart(2, "0"))
    .join("");
}

function toText(hex: string): string {
  const parsed = parseHexPayload(hex);
  if (!parsed || parsed.length === 0) {
    return "";
  }
  const text = new TextDecoder("utf-8", { fatal: false }).decode(parsed);
  // Only show text that is printable.
  return /^[\x20-\x7e\t\r\n]*$/.test(text) ? text : "";
}

const kindTag = (kind: RelayGatewayEventKind) => {
  switch (kind) {
    case RelayGatewayEventKind.HEARTBEAT:
      return <Tag color="blue">heartbeat</Tag>;
    case RelayGatewayEventKind.PROPRIETARY:
      return <Tag color="green">event</Tag>;
    case RelayGatewayEventKind.COMMAND:
      return <Tag color="orange">command</Tag>;
  }
};

function RelayGatewayMesh(props: IProps) {
  const { tenantId, relayId, meshState, isGatewayAdmin, onRefresh } = props;
  const [events, setEvents] = useState<EventRow[]>([]);
  const [form] = Form.useForm<CommandForm>();

  const loadEvents = useCallback(() => {
    const req = new ListRelayGatewayEventsRequest();
    req.setTenantId(tenantId);
    req.setRelayId(relayId);
    req.setLimit(100);

    GatewayStore.listRelayGatewayEvents(req, (resp: ListRelayGatewayEventsResponse) => {
      setEvents(
        resp.getResultList().map((e, i) => ({
          key: i,
          time: e.getTime()?.toDate(),
          kind: e.getKind(),
          borderGatewayId: e.getBorderGatewayId(),
          type: e.getType(),
          payload: toHex(e.getPayload()),
          hopCount: e.getHopCount(),
        })),
      );
    });
  }, [tenantId, relayId]);

  useEffect(() => {
    loadEvents();
  }, [loadEvents]);

  const refresh = () => {
    onRefresh();
    loadEvents();
  };

  const onSend = (v: CommandForm) => {
    const payload = parseHexPayload(v.payload || "");
    if (!payload) {
      return;
    }
    const req = new SendRelayGatewayCommandRequest();
    req.setTenantId(tenantId);
    req.setRelayId(relayId);
    req.setCommandType(v.commandType);
    req.setPayload(payload);

    GatewayStore.sendRelayGatewayCommand(req, () => {
      form.resetFields(["payload"]);
      loadEvents();
    });
  };

  const path = meshState?.getRelayPathList() || [];
  const pathRows = [
    { key: "self", node: <Typography.Text strong>{relayId} (this relay)</Typography.Text>, rssi: "", snr: "" },
    ...path.map((h, i) => ({
      key: `hop-${i}`,
      node: <Typography.Text code>{h.getRelayId()}</Typography.Text>,
      rssi: `${h.getRssi()} dBm`,
      snr: `${h.getSnr()} dB`,
    })),
    ...(meshState
      ? [
          {
            key: "border",
            node: (
              <Link to={`/tenants/${tenantId}/gateways/${meshState.getBorderGatewayId()}`}>
                {meshState.getBorderGatewayId()} (border gateway)
              </Link>
            ),
            rssi: "",
            snr: "",
          },
        ]
      : []),
  ];

  const eventColumns: ColumnsType<EventRow> = [
    {
      title: "Time",
      dataIndex: "time",
      key: "time",
      width: 200,
      render: (t?: Date) => (t ? format(t, "yyyy-MM-dd HH:mm:ss") : ""),
    },
    { title: "Kind", dataIndex: "kind", key: "kind", width: 120, render: kindTag },
    {
      title: "Type",
      dataIndex: "type",
      key: "type",
      width: 80,
      render: (t: number, r: EventRow) => (r.kind === RelayGatewayEventKind.HEARTBEAT ? "" : t),
    },
    {
      title: "Hops",
      dataIndex: "hopCount",
      key: "hopCount",
      width: 80,
      render: (h: number, r: EventRow) => (r.kind === RelayGatewayEventKind.HEARTBEAT ? h : ""),
    },
    {
      title: "Payload",
      dataIndex: "payload",
      key: "payload",
      render: (hex: string) => {
        const text = toText(hex);
        return (
          <Space orientation="vertical" size={0}>
            <Typography.Text code copyable={hex !== ""}>
              {hex}
            </Typography.Text>
            {text !== "" && <Typography.Text type="secondary">{text}</Typography.Text>}
          </Space>
        );
      },
    },
    { title: "Border gateway", dataIndex: "borderGatewayId", key: "borderGatewayId", width: 180 },
  ];

  return (
    <Space orientation="vertical" style={{ width: "100%" }} size="large">
      <Space style={{ width: "100%", justifyContent: "space-between" }}>
        <Typography.Title level={5} style={{ margin: 0 }}>
          Mesh path
        </Typography.Title>
        <Button onClick={refresh}>Refresh</Button>
      </Space>
      {meshState ? (
        <>
          <Descriptions bordered size="small" column={{ xs: 1, md: 3 }}>
            <Descriptions.Item label="Border gateway">{meshState.getBorderGatewayId()}</Descriptions.Item>
            <Descriptions.Item label="Radio hops">{path.length + 1}</Descriptions.Item>
            <Descriptions.Item label="Last heartbeat">
              {meshState.getTime() ? format(meshState.getTime()!.toDate(), "yyyy-MM-dd HH:mm:ss") : ""}
            </Descriptions.Item>
          </Descriptions>
          <Table
            size="small"
            pagination={false}
            dataSource={pathRows}
            scroll={{ x: true }}
            columns={[
              { title: "Hop", key: "hop", width: 70, render: (_v, _r, i) => i },
              { title: "Gateway", dataIndex: "node", key: "node" },
              { title: "RSSI (into this hop)", dataIndex: "rssi", key: "rssi" },
              { title: "SNR (into this hop)", dataIndex: "snr", key: "snr" },
            ]}
          />
          <Typography.Text type="secondary">
            RSSI and SNR are measured by the relay that received the heartbeat. The last hop into the border gateway is
            not reported by the Gateway Mesh.
          </Typography.Text>
        </>
      ) : (
        <Empty description="No heartbeat received yet. The path appears after the next heartbeat of this relay." />
      )}

      <Typography.Title level={5} style={{ margin: 0 }}>
        Send command
      </Typography.Title>
      <Form
        form={form}
        layout="inline"
        onFinish={onSend}
        initialValues={{ commandType: 128, payload: "" }}
        disabled={!isGatewayAdmin || !meshState}
      >
        <Form.Item
          label="Command type"
          name="commandType"
          rules={[{ required: true, type: "number", min: 128, max: 255, message: "128 - 255" }]}
        >
          <InputNumber min={128} max={255} />
        </Form.Item>
        <Form.Item
          label="Payload (HEX)"
          name="payload"
          rules={[
            {
              validator: (_r, v: string) =>
                parseHexPayload(v || "") ? Promise.resolve() : Promise.reject(new Error("HEX, max. 255 bytes")),
            },
          ]}
        >
          <Input placeholder="010203" style={{ width: 280 }} />
        </Form.Item>
        <Form.Item>
          <Button type="primary" htmlType="submit">
            Send
          </Button>
        </Form.Item>
      </Form>
      <Typography.Text type="secondary">
        The relay runs the command configured for this type in its Gateway Mesh configuration ([commands.commands]) and
        returns the output as an event with the same type.
      </Typography.Text>

      <Typography.Title level={5} style={{ margin: 0 }}>
        Events
      </Typography.Title>
      <Table size="small" dataSource={events} columns={eventColumns} pagination={{ pageSize: 20 }} scroll={{ x: true }} />
    </Space>
  );
}

export default RelayGatewayMesh;
