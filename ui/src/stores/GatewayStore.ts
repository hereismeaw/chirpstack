import { notification } from "antd";
import { EventEmitter } from "events";
import { GatewayServiceClient } from "@chirpstack/chirpstack-api-grpc-web/api/gateway_grpc_web_pb";
import * as google_protobuf_empty_pb from "google-protobuf/google/protobuf/empty_pb";
import type {
  CreateGatewayRequest,
  GetGatewayRequest,
  GetGatewayResponse,
  UpdateGatewayRequest,
  DeleteGatewayRequest,
  ListGatewaysRequest,
  ListGatewaysResponse,
  GetGatewayMetricsRequest,
  GetGatewayMetricsResponse,
  GetGatewayDutyCycleMetricsRequest,
  GetGatewayDutyCycleMetricsResponse,
  GenerateGatewayClientCertificateRequest,
  GenerateGatewayClientCertificateResponse,
  GetRelayGatewayRequest,
  GetRelayGatewayResponse,
  ListRelayGatewaysRequest,
  ListRelayGatewaysResponse,
  UpdateRelayGatewayRequest,
  DeleteRelayGatewayRequest,
  SendRelayGatewayCommandRequest,
  ListRelayGatewayEventsRequest,
  ListRelayGatewayEventsResponse,
  GetMiotyRfConfigRequest,
  GetMiotyRfConfigResponse,
  UpdateMiotyRfConfigRequest,
  GetMiotyServiceCenterRequest,
  GetMiotyServiceCenterResponse,
  GetMiotyKeyStatusResponse,
  RotateMiotyMasterKeyResponse,
  ExportMiotyMasterKeyResponse,
  RotateMiotyDataKeyResponse,
} from "@chirpstack/chirpstack-api-grpc-web/api/gateway_pb";

import type { RpcError } from "grpc-web";

import SessionStore from "./SessionStore";
import { HandleError } from "./helpers";

class GatewayStore extends EventEmitter {
  client: GatewayServiceClient;

  constructor() {
    super();
    this.client = new GatewayServiceClient("");
  }

  create = (req: CreateGatewayRequest, callbackFunc: () => void) => {
    this.client.create(req, SessionStore.getMetadata(), err => {
      if (err !== null) {
        HandleError(err);
        return;
      }

      notification.success({
        title: "Gateway created",
        duration: 3,
      });

      callbackFunc();
    });
  };

  get = (req: GetGatewayRequest, callbackFunc: (resp: GetGatewayResponse) => void) => {
    this.client.get(req, SessionStore.getMetadata(), (err, resp) => {
      if (err !== null) {
        HandleError(err);
        return;
      }

      callbackFunc(resp);
    });
  };

  update = (req: UpdateGatewayRequest, callbackFunc: () => void) => {
    this.client.update(req, SessionStore.getMetadata(), err => {
      if (err !== null) {
        HandleError(err);
        return;
      }

      notification.success({
        title: "Gateway updated",
        duration: 3,
      });

      callbackFunc();
    });
  };

  delete = (req: DeleteGatewayRequest, callbackFunc: () => void) => {
    this.client.delete(req, SessionStore.getMetadata(), err => {
      if (err !== null) {
        HandleError(err);
        return;
      }

      notification.success({
        title: "Gateway deleted",
        duration: 3,
      });

      callbackFunc();
    });
  };

  list = (req: ListGatewaysRequest, callbackFunc: (resp: ListGatewaysResponse) => void) => {
    this.client.list(req, SessionStore.getMetadata(), (err, resp) => {
      if (err !== null) {
        HandleError(err);
        return;
      }

      callbackFunc(resp);
    });
  };

  getMetrics = (req: GetGatewayMetricsRequest, callbackFunc: (resp: GetGatewayMetricsResponse) => void) => {
    this.client.getMetrics(req, SessionStore.getMetadata(), (err, resp) => {
      if (err !== null) {
        HandleError(err);
        return;
      }

      callbackFunc(resp);
    });
  };

  getDutyCycleMetrics = (
    req: GetGatewayDutyCycleMetricsRequest,
    callbackFunc: (resp: GetGatewayDutyCycleMetricsResponse) => void,
  ) => {
    this.client.getDutyCycleMetrics(req, SessionStore.getMetadata(), (err, resp) => {
      if (err !== null) {
        HandleError(err);
        return;
      }

      callbackFunc(resp);
    });
  };

  generateClientCertificate = (
    req: GenerateGatewayClientCertificateRequest,
    callbackFunc: (resp: GenerateGatewayClientCertificateResponse) => void,
  ) => {
    this.client.generateClientCertificate(req, SessionStore.getMetadata(), (err, resp) => {
      if (err !== null) {
        HandleError(err);
        return;
      }

      callbackFunc(resp);
    });
  };

  getRelayGateway = (req: GetRelayGatewayRequest, callbackFunc: (resp: GetRelayGatewayResponse) => void) => {
    this.client.getRelayGateway(req, SessionStore.getMetadata(), (err, resp) => {
      if (err !== null) {
        HandleError(err);
        return;
      }

      callbackFunc(resp);
    });
  };

  listRelayGateways = (req: ListRelayGatewaysRequest, callbackFunc: (resp: ListRelayGatewaysResponse) => void) => {
    this.client.listRelayGateways(req, SessionStore.getMetadata(), (err, resp) => {
      if (err !== null) {
        HandleError(err);
        return;
      }

      callbackFunc(resp);
    });
  };

  updateRelayGateway = (req: UpdateRelayGatewayRequest, callbackFunc: () => void) => {
    this.client.updateRelayGateway(req, SessionStore.getMetadata(), err => {
      if (err !== null) {
        HandleError(err);
        return;
      }

      notification.success({
        title: "Relay Gateway updated",
        duration: 3,
      });

      callbackFunc();
    });
  };

  sendRelayGatewayCommand = (req: SendRelayGatewayCommandRequest, callbackFunc: () => void) => {
    this.client.sendRelayGatewayCommand(req, SessionStore.getMetadata(), err => {
      if (err !== null) {
        HandleError(err);
        return;
      }

      notification.success({
        title: "Mesh command sent",
        duration: 3,
      });

      callbackFunc();
    });
  };

  listRelayGatewayEvents = (
    req: ListRelayGatewayEventsRequest,
    callbackFunc: (resp: ListRelayGatewayEventsResponse) => void,
  ) => {
    this.client.listRelayGatewayEvents(req, SessionStore.getMetadata(), (err, resp) => {
      if (err !== null) {
        HandleError(err);
        return;
      }

      callbackFunc(resp);
    });
  };

  deleteRelayGateway = (req: DeleteRelayGatewayRequest, callbackFunc: () => void) => {
    this.client.deleteRelayGateway(req, SessionStore.getMetadata(), err => {
      if (err !== null) {
        HandleError(err);
        return;
      }

      notification.success({
        title: "Relay Gateway deleted",
        duration: 3,
      });

      callbackFunc();
    });
  };

  // Desired mioty regional RF policy of a Base Station. The optional error
  // callback lets a view render an inline error state (e.g. a backend that
  // does not implement the RPC) in addition to the standard notification.
  getMiotyRfConfig = (
    req: GetMiotyRfConfigRequest,
    callbackFunc: (resp: GetMiotyRfConfigResponse) => void,
    errorFunc?: (err: RpcError) => void,
  ) => {
    this.client.getMiotyRfConfig(req, SessionStore.getMetadata(), (err, resp) => {
      if (err !== null) {
        HandleError(err);
        if (errorFunc) {
          errorFunc(err);
        }
        return;
      }

      callbackFunc(resp);
    });
  };

  // Read-only status of the native mioty Service Center for one tenant.
  getMiotyServiceCenter = (
    req: GetMiotyServiceCenterRequest,
    callbackFunc: (resp: GetMiotyServiceCenterResponse) => void,
    errorFunc?: (err: RpcError) => void,
  ) => {
    this.client.getMiotyServiceCenter(req, SessionStore.getMetadata(), (err, resp) => {
      if (err !== null) {
        HandleError(err);
        if (errorFunc) {
          errorFunc(err);
        }
        return;
      }

      callbackFunc(resp);
    });
  };

  // Encryption at rest of the mioty End Point keys (global administrators).
  getMiotyKeyStatus = (
    callbackFunc: (resp: GetMiotyKeyStatusResponse) => void,
    errorFunc?: (err: RpcError) => void,
  ) => {
    this.client.getMiotyKeyStatus(new google_protobuf_empty_pb.Empty(), SessionStore.getMetadata(), (err, resp) => {
      if (err !== null) {
        HandleError(err);
        errorFunc?.(err);
        return;
      }
      callbackFunc(resp);
    });
  };

  rotateMiotyMasterKey = (
    callbackFunc: (resp: RotateMiotyMasterKeyResponse) => void,
    errorFunc?: (err: RpcError) => void,
  ) => {
    this.client.rotateMiotyMasterKey(new google_protobuf_empty_pb.Empty(), SessionStore.getMetadata(), (err, resp) => {
      if (err !== null) {
        HandleError(err);
        errorFunc?.(err);
        return;
      }
      callbackFunc(resp);
    });
  };

  exportMiotyMasterKey = (
    callbackFunc: (resp: ExportMiotyMasterKeyResponse) => void,
    errorFunc?: (err: RpcError) => void,
  ) => {
    this.client.exportMiotyMasterKey(new google_protobuf_empty_pb.Empty(), SessionStore.getMetadata(), (err, resp) => {
      if (err !== null) {
        HandleError(err);
        errorFunc?.(err);
        return;
      }
      callbackFunc(resp);
    });
  };

  rotateMiotyDataKey = (
    callbackFunc: (resp: RotateMiotyDataKeyResponse) => void,
    errorFunc?: (err: RpcError) => void,
  ) => {
    this.client.rotateMiotyDataKey(new google_protobuf_empty_pb.Empty(), SessionStore.getMetadata(), (err, resp) => {
      if (err !== null) {
        HandleError(err);
        errorFunc?.(err);
        return;
      }
      callbackFunc(resp);
    });
  };

  updateMiotyRfConfig = (
    req: UpdateMiotyRfConfigRequest,
    callbackFunc: () => void,
    errorFunc?: (err: RpcError) => void,
  ) => {
    this.client.updateMiotyRfConfig(req, SessionStore.getMetadata(), err => {
      if (err !== null) {
        HandleError(err);
        if (errorFunc) {
          errorFunc(err);
        }
        return;
      }

      notification.success({
        title: "RF policy updated",
        duration: 3,
      });

      callbackFunc();
    });
  };
}

const gatewayStore = new GatewayStore();
export default gatewayStore;
