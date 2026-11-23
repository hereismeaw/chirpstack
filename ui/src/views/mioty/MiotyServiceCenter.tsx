import { useCallback, useEffect, useState } from "react";
import { Link } from "react-router";

import {
  Alert,
  Badge,
  Breadcrumb,
  Button,
  Card,
  Col,
  Descriptions,
  Row,
  Space,
  Statistic,
  Table,
  Tag,
  Typography,
} from "antd";
import type { ColumnsType } from "antd/es/table";

import type { Tenant } from "@chirpstack/chirpstack-api-grpc-web/api/tenant_pb";
import type {
  GetMiotyServiceCenterResponse,
  MiotyBaseStationSession,
} from "@chirpstack/chirpstack-api-grpc-web/api/gateway_pb";
import { GetMiotyServiceCenterRequest } from "@chirpstack/chirpstack-api-grpc-web/api/gateway_pb";

import PageHeader from "../../components/PageHeader";
import GatewayStore from "../../stores/GatewayStore";
import { format_dt_from_secs, useTitle } from "../helpers";

interface IProps {
  tenant: Tenant;
}

/** Interval of the automatic status refresh. */
export const REFRESH_MS = 10_000;
/** Mirrors STATUS_SESSION_LIMIT in chirpstack/src/mioty/mod.rs. */
const SESSION_LIMIT = 200;

type Status = GetMiotyServiceCenterResponse.AsObject;
type Session = MiotyBaseStationSession.AsObject;

function secondary(text: string) {
  return <Typography.Text type="secondary">{text}</Typography.Text>;
}

function ListenerState(props: { status: Status }) {
  if (!props.status.enabled) {
    return <Badge status="default" text="Disabled in server configuration" />;
  }
  if (!props.status.listening) {
    return <Badge status="error" text="Enabled, but not accepting connections" />;
  }
  return <Badge status="success" text="Listening" />;
}

function SessionState(props: { session: Session }) {
  if (props.session.active) {
    return <Badge status="success" text="Active" />;
  }
  return <Badge status="warning" text="Lease expired" />;
}

function MiotyServiceCenter(props: IProps) {
  const tenantId = props.tenant.getId();
  const [status, setStatus] = useState<Status>();
  const [failed, setFailed] = useState<boolean>(false);
  const [loading, setLoading] = useState<boolean>(false);
  // Incremented by the Refresh button; restarts loading after a failure.
  const [generation, setGeneration] = useState<number>(0);
  useTitle("Tenants", props.tenant.getName(), "mioty Service Center");

  const refresh = useCallback(() => setGeneration(g => g + 1), []);

  useEffect(() => {
    let active = true;
    let timer: ReturnType<typeof setTimeout> | undefined;

    const load = () => {
      const req = new GetMiotyServiceCenterRequest();
      req.setTenantId(tenantId);
      setLoading(true);
      GatewayStore.getMiotyServiceCenter(
        req,
        resp => {
          if (!active) {
            return;
          }
          setStatus(resp.toObject());
          setFailed(false);
          setLoading(false);
          timer = setTimeout(load, REFRESH_MS);
        },
        () => {
          if (!active) {
            return;
          }
          // Stop polling: every failed request raises an error notification.
          setFailed(true);
          setLoading(false);
        },
      );
    };
    load();

    return () => {
      active = false;
      if (timer !== undefined) {
        clearTimeout(timer);
      }
    };
  }, [tenantId, generation]);

  const columns: ColumnsType<Session> = [
    {
      title: "Session",
      key: "state",
      render: (_text, record) => <SessionState session={record} />,
    },
    {
      title: "Base Station",
      dataIndex: "name",
      key: "name",
      render: (text, record) => <Link to={`/tenants/${tenantId}/gateways/${record.gatewayId}`}>{text}</Link>,
    },
    { title: "EUI", dataIndex: "gatewayId", key: "gatewayId" },
    {
      title: "Connection held by",
      key: "owner",
      render: (_text, record) => {
        if (!record.active) {
          return secondary("No owner");
        }
        return record.heldByThisInstance ? "This server instance" : "Another server instance";
      },
    },
    {
      title: "Lease expires",
      key: "leaseExpiresAt",
      render: (_text, record) =>
        record.leaseExpiresAt ? format_dt_from_secs(record.leaseExpiresAt.seconds) : secondary("Unknown"),
    },
    {
      title: "Pending downlinks",
      dataIndex: "pendingDownlinks",
      key: "pendingDownlinks",
    },
    {
      title: "BSSCI version (reported)",
      key: "bssci",
      render: (_text, record) => record.reportedBssciVersion || secondary("Not reported"),
    },
    {
      title: "Resumed",
      key: "resumed",
      render: (_text, record) => (record.active ? (record.resumed ? "Yes" : "No") : secondary("–")),
    },
    {
      title: "Last seen",
      key: "lastSeenAt",
      render: (_text, record) =>
        record.lastSeenAt ? format_dt_from_secs(record.lastSeenAt.seconds) : secondary("Never"),
    },
  ];

  const sessions = status?.sessionsList ?? [];
  const expired = sessions.filter(s => !s.active).length;

  return (
    <Space orientation="vertical" style={{ width: "100%" }} size="large">
      <PageHeader
        breadcrumbRender={() => (
          <Breadcrumb
            items={[
              { title: "Tenants" },
              { title: <Link to={`/tenants/${tenantId}`}>{props.tenant.getName()}</Link> },
              { title: <Link to={`/tenants/${tenantId}/mioty`}>mioty Network</Link> },
              { title: "Service Center" },
            ]}
          />
        )}
        title="mioty Service Center"
        extra={
          <Button onClick={refresh} loading={loading}>
            Refresh
          </Button>
        }
      />

      {failed && (
        <Alert
          type="error"
          showIcon
          title="The Service Center status could not be loaded"
          description="Automatic refresh is paused. Use Refresh to try again."
        />
      )}
      {status && !status.enabled && (
        <Alert
          type="warning"
          showIcon
          title="The native mioty backend is disabled on this server instance"
          description="Base Stations cannot connect to this instance. Registered Base Stations and End Points are still counted below."
        />
      )}
      {status && status.enabled && !status.listening && (
        <Alert
          type="error"
          showIcon
          title="The BSSCI listener of this server instance is not accepting connections"
          description="Inspect the server log of this instance."
        />
      )}

      <Card title="Service Center" loading={!status && !failed}>
        {status && (
          <Space orientation="vertical" style={{ width: "100%" }} size="middle">
            <Descriptions
              bordered
              size="small"
              column={{ xs: 1, md: 2 }}
              items={[
                { key: "state", label: "BSSCI listener", children: <ListenerState status={status} /> },
                {
                  key: "eui",
                  label: "Service Center EUI",
                  children: status.serviceCenterEui ? (
                    <code>{status.serviceCenterEui}</code>
                  ) : (
                    secondary("Not configured")
                  ),
                },
                {
                  key: "port",
                  label: "Listener TCP port",
                  children: status.listening ? status.listenerPort : secondary("Not listening"),
                },
                { key: "version", label: "BSSCI version", children: status.bssciVersion },
                { key: "tls", label: "Transport", children: "TLS with mutual certificate authentication" },
                { key: "lease", label: "Session lease", children: `${status.sessionLeaseSecs} s` },
                { key: "idle", label: "Idle timeout", children: `${status.idleTimeoutSecs} s` },
                { key: "frame", label: "Maximum frame size", children: `${status.maxFrameSize} bytes` },
              ]}
            />
            <Typography.Text type="secondary">
              This Service Center is the native mioty backend embedded in this ChirpStack server, not an external
              Service Center product. Listener state and configuration describe the server instance that answered this
              request; sessions and counts come from the shared database. The host name Base Stations connect to depends
              on the deployment and is not known to the server.
            </Typography.Text>
          </Space>
        )}
      </Card>

      {status && (
        <Row gutter={[24, 24]}>
          <Col xs={24} md={12} lg={6}>
            <Card>
              <Statistic
                title="Base Stations with an active session"
                value={status.activeSessionCount}
                suffix={`/ ${status.baseStationCount}`}
              />
            </Card>
          </Col>
          <Col xs={24} md={12} lg={6}>
            <Card>
              <Statistic
                title="Attached End Points"
                value={status.attachedEndPointCount}
                suffix={`/ ${status.endPointCount}`}
              />
            </Card>
          </Col>
          <Col xs={24} md={12} lg={6}>
            <Card>
              <Statistic title="Disabled End Points" value={status.disabledEndPointCount} />
              <Typography.Text type="secondary">Class Z (uplink-only): {status.classZEndPointCount}</Typography.Text>
            </Card>
          </Col>
          <Col xs={24} md={12} lg={6}>
            <Card>
              <Statistic title="Pending downlinks" value={status.pendingDownlinkCount} />
              <Typography.Text type="secondary">Reserved, transmission result not yet reported</Typography.Text>
            </Card>
          </Col>
        </Row>
      )}

      <Card
        title="Base Station sessions"
        extra={<Link to={`/tenants/${tenantId}/mioty`}>All Base Stations</Link>}
        loading={!status && !failed}
      >
        {status && (
          <Space orientation="vertical" style={{ width: "100%" }} size="middle">
            {expired > 0 && (
              <Alert
                type="warning"
                showIcon
                title={`${expired} session${expired === 1 ? " has" : "s have"} an expired lease`}
                description="The owning server instance stopped renewing it, for example after a crash. The Base Station can reconnect to any instance."
              />
            )}
            {status.activeSessionCount > SESSION_LIMIT && (
              <Tag color="orange">
                Showing the first {SESSION_LIMIT} sessions by EUI of {status.activeSessionCount} active
              </Tag>
            )}
            <Table
              columns={columns}
              dataSource={sessions}
              rowKey="gatewayId"
              scroll={{ x: "max-content" }}
              size="small"
              pagination={sessions.length > 20 ? { pageSize: 20 } : false}
              locale={{ emptyText: "No Base Station of this tenant is connected" }}
            />
            <Typography.Text type="secondary">
              A session exists while a server instance owns the BSSCI connection of a Base Station. Base Stations
              without a session are listed under mioty Network.
            </Typography.Text>
          </Space>
        )}
      </Card>
    </Space>
  );
}

export default MiotyServiceCenter;
