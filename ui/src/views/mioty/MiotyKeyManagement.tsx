import { useCallback, useEffect, useState } from "react";

import {
  Alert,
  Breadcrumb,
  Button,
  Card,
  Col,
  Descriptions,
  Modal,
  Popconfirm,
  Row,
  Space,
  Statistic,
  Typography,
} from "antd";

import type {
  ExportMiotyMasterKeyResponse,
  GetMiotyKeyStatusResponse,
} from "@chirpstack/chirpstack-api-grpc-web/api/gateway_pb";

import PageHeader from "../../components/PageHeader";
import GatewayStore from "../../stores/GatewayStore";
import { format_dt_from_secs, useTitle } from "../helpers";

type Status = GetMiotyKeyStatusResponse.AsObject;
type Exported = ExportMiotyMasterKeyResponse.AsObject;

/** Offer the exported master key as a file, as stored on the server. */
export function downloadKey(exported: Exported) {
  const blob = new Blob([`${exported.masterKey}\n`], { type: "text/plain" });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = `mioty-master-${exported.masterKeyFingerprint}.key`;
  a.click();
  URL.revokeObjectURL(url);
}

function Fingerprint(props: { value: string }) {
  return <Typography.Text code>{props.value.replace(/(.{4})(?!$)/g, "$1 ")}</Typography.Text>;
}

/**
 * Encryption at rest of the mioty End Point keys. The master key is a file on
 * the server; it wraps the data keys that encrypt the End Point keys.
 */
function MiotyKeyManagement() {
  const [status, setStatus] = useState<Status>();
  const [busy, setBusy] = useState<string>("");
  const [exported, setExported] = useState<Exported>();
  const [message, setMessage] = useState<string>("");
  useTitle("mioty Key Management");

  const load = useCallback(() => {
    GatewayStore.getMiotyKeyStatus(resp => setStatus(resp.toObject()));
  }, []);

  useEffect(load, [load]);

  const done = () => {
    setBusy("");
    load();
  };

  const rotateMaster = () => {
    setBusy("master");
    GatewayStore.rotateMiotyMasterKey(resp => {
      setMessage(
        `New master key ${resp.getMasterKeyFingerprint()}. The previous key file was kept as ${resp.getBackupFile()}. ` +
          "Copy the new key file to every server instance and back it up.",
      );
      done();
    }, done);
  };

  const rotateData = () => {
    setBusy("data");
    GatewayStore.rotateMiotyDataKey(resp => {
      setMessage(`Data key ${resp.getDataKeyId()} is active; ${resp.getEndPointCount()} End Points re-encrypted.`);
      done();
    }, done);
  };

  const exportKey = () => {
    setBusy("export");
    GatewayStore.exportMiotyMasterKey(resp => {
      setExported(resp.toObject());
      setBusy("");
    }, done);
  };

  const enabled = status?.enabled ?? false;

  return (
    <Space orientation="vertical" style={{ width: "100%" }} size="large">
      <PageHeader
        breadcrumbRender={() => (
          <Breadcrumb
            items={[{ title: <span>Network Server</span> }, { title: <span>mioty Key Management</span> }]}
          />
        )}
        title="mioty Key Management"
      />
      {message !== "" && <Alert type="success" showIcon closable={{ onClose: () => setMessage("") }} title={message} />}
      {status && !enabled && (
        <Alert
          type="warning"
          showIcon
          title="mioty End Point keys are stored unencrypted"
          description="Set mioty.master_key_file in the server configuration and restart. A master key is generated when the file does not exist."
        />
      )}
      {status && enabled && (
        <>
          <Card title="Master key">
            <Descriptions column={1} bordered size="small">
              <Descriptions.Item label="Key file on this server">
                <Typography.Text code>{status.masterKeyFile}</Typography.Text>
              </Descriptions.Item>
              <Descriptions.Item label="Fingerprint">
                <Fingerprint value={status.masterKeyFingerprint} />
              </Descriptions.Item>
            </Descriptions>
            <Typography.Paragraph type="secondary" style={{ marginTop: 16 }}>
              Without the master key the End Point keys cannot be recovered. Keep a backup outside this server and compare
              its fingerprint with the one above.
            </Typography.Paragraph>
            <Space wrap>
              <Popconfirm
                title="Show the master key?"
                description="Anyone holding it, together with a database copy, can read the End Point keys."
                onConfirm={exportKey}
              >
                <Button loading={busy === "export"}>Back up master key</Button>
              </Popconfirm>
              <Popconfirm
                title="Rotate the master key?"
                description="Other server instances keep working with their loaded keys, but need the new key file before the next restart."
                onConfirm={rotateMaster}
              >
                <Button danger loading={busy === "master"}>
                  Rotate master key
                </Button>
              </Popconfirm>
            </Space>
          </Card>
          <Card title="Data key">
            <Row gutter={24}>
              <Col span={6}>
                <Statistic title="Active data key" value={status.activeDataKeyId} />
              </Col>
              <Col span={6}>
                <Statistic title="End Points" value={status.endPointCount} />
              </Col>
              <Col span={6}>
                <Statistic title="Unencrypted End Points" value={status.unencryptedEndPointCount} />
              </Col>
              <Col span={6}>
                <Statistic title="On an earlier data key" value={status.previousDataKeyEndPointCount} />
              </Col>
            </Row>
            <Typography.Paragraph type="secondary" style={{ marginTop: 16 }}>
              Created{" "}
              {status.activeDataKeyCreatedAt ? format_dt_from_secs(status.activeDataKeyCreatedAt.seconds) : "-"};{" "}
              {status.dataKeyCount} data key(s) stored.
            </Typography.Paragraph>
            <Popconfirm
              title="Rotate the data key?"
              description="All End Point keys are re-encrypted in one transaction."
              onConfirm={rotateData}
            >
              <Button loading={busy === "data"}>Rotate data key</Button>
            </Popconfirm>
          </Card>
        </>
      )}
      <Modal
        open={exported !== undefined}
        title="mioty master key"
        onCancel={() => setExported(undefined)}
        destroyOnHidden
        footer={[
          <Button key="download" onClick={() => exported && downloadKey(exported)}>
            Download key file
          </Button>,
          <Button key="close" type="primary" onClick={() => setExported(undefined)}>
            Close
          </Button>,
        ]}
      >
        {exported && (
          <Space orientation="vertical" style={{ width: "100%" }}>
            <Alert
              type="warning"
              showIcon
              title="Store this key offline. To restore, write it to the master key file of the server."
            />
            <Typography.Paragraph copyable={{ text: exported.masterKey }} code style={{ wordBreak: "break-all" }}>
              {exported.masterKey}
            </Typography.Paragraph>
            <div>
              Fingerprint: <Fingerprint value={exported.masterKeyFingerprint} />
            </div>
          </Space>
        )}
      </Modal>
    </Space>
  );
}

export default MiotyKeyManagement;
