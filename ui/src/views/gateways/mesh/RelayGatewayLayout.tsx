import { useState, useEffect, useCallback } from "react";

import { Route, Routes, Link, useParams, useNavigate, useLocation } from "react-router";

import { Space, Breadcrumb, Card, Button, Menu } from "antd";

import type { Tenant } from "@chirpstack/chirpstack-api-grpc-web/api/tenant_pb";
import type {
  RelayGateway,
  GetRelayGatewayResponse,
  RelayGatewayMeshState,
} from "@chirpstack/chirpstack-api-grpc-web/api/gateway_pb";
import { GetRelayGatewayRequest, DeleteRelayGatewayRequest } from "@chirpstack/chirpstack-api-grpc-web/api/gateway_pb";

import Admin from "../../../components/Admin";
import SessionStore from "../../../stores/SessionStore";
import GatewayStore from "../../../stores/GatewayStore";
import DeleteConfirm from "../../../components/DeleteConfirm";
import PageHeader from "../../../components/PageHeader";

import EditRelayGateway from "./EditRelayGateway";
import RelayGatewayMesh from "./RelayGatewayMesh";
import { useTitle } from "../../helpers";

interface IProps {
  tenant: Tenant;
}

function RelayGatewayLayout(props: IProps) {
  const { relayId } = useParams();
  const navigate = useNavigate();
  const location = useLocation();
  const [relayGateway, setRelayGateway] = useState<RelayGateway | undefined>(undefined);
  const [meshState, setMeshState] = useState<RelayGatewayMeshState | undefined>(undefined);
  useTitle("Tenants", props.tenant.getName(), "Gateway Mesh", "Relay Gateways", relayGateway?.getName());

  const tenantId = props.tenant.getId();
  const loadRelayGateway = useCallback(() => {
    const req = new GetRelayGatewayRequest();
    req.setTenantId(tenantId);
    req.setRelayId(relayId!);

    GatewayStore.getRelayGateway(req, (resp: GetRelayGatewayResponse) => {
      setRelayGateway(resp.getRelayGateway());
      setMeshState(resp.getMeshState());
    });
  }, [tenantId, relayId]);

  useEffect(() => {
    loadRelayGateway();
  }, [loadRelayGateway]);

  const deleteRelayGateway = () => {
    const req = new DeleteRelayGatewayRequest();
    req.setTenantId(props.tenant.getId());
    req.setRelayId(relayId!);

    GatewayStore.deleteRelayGateway(req, () => {
      void navigate(`/tenants/${props.tenant.getId()}/gateways/mesh/relays`);
    });
  };

  if (!relayGateway) {
    return null;
  }

  const tab = location.pathname.endsWith("/mesh") ? "mesh" : "edit";
  const baseUrl = `/tenants/${tenantId}/gateways/mesh/relays/${relayGateway.getRelayId()}`;

  const isGatewayAdmin =
    SessionStore.isAdmin() ||
    SessionStore.isTenantAdmin(props.tenant.getId()) ||
    SessionStore.isTenantGatewayAdmin(props.tenant.getId());

  return (
    <Space orientation="vertical" style={{ width: "100%" }} size="large">
      <PageHeader
        breadcrumbRender={() => (
          <Breadcrumb
            items={[
              { title: "Tenants" },
              { title: <Link to={`/tenants/${props.tenant.getId()}`}>{props.tenant.getName()}</Link> },
              { title: "Gateway Mesh" },
              { title: <Link to={`/tenants/${props.tenant.getId()}/gateways/mesh/relays`}>Relay Gateways</Link> },
              { title: relayGateway.getName() },
            ]}
          />
        )}
        title={relayGateway.getName()}
        subTitle={`relay id: ${relayGateway.getRelayId()}`}
        extra={[
          <Admin tenantId={props.tenant.getId()} isGatewayAdmin={isGatewayAdmin} key="delete-relay-gateway">
            <DeleteConfirm confirm={relayGateway.getName()} typ="relay gateway" onConfirm={deleteRelayGateway}>
              <Button danger type="primary">
                Delete Relay Gateway
              </Button>
            </DeleteConfirm>
          </Admin>,
        ]}
      />
      <Card>
        <Menu
          mode="horizontal"
          selectedKeys={[tab]}
          style={{ marginBottom: 24 }}
          items={[
            { key: "edit", label: <Link to={`${baseUrl}/edit`}>Configuration</Link> },
            { key: "mesh", label: <Link to={`${baseUrl}/mesh`}>Mesh</Link> },
          ]}
        />
        <Routes>
          <Route path="/edit" element={<EditRelayGateway relayGateway={relayGateway} />} />
          <Route
            path="/mesh"
            element={
              <RelayGatewayMesh
                tenantId={tenantId}
                relayId={relayGateway.getRelayId()}
                meshState={meshState}
                isGatewayAdmin={isGatewayAdmin}
                onRefresh={loadRelayGateway}
              />
            }
          />
        </Routes>
      </Card>
    </Space>
  );
}

export default RelayGatewayLayout;
