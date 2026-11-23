import type React from "react";
import { Space, Row, Col, Typography } from "antd";

interface IProps {
  title: React.ReactNode;
  subTitle?: React.ReactNode;
  breadcrumbRender?: () => React.ReactNode;
  extra?: React.ReactNode;
  children?: React.ReactNode;
}

function PageHeader(props: IProps) {
  return (
    <Space
      orientation="vertical"
      className="page-header"
      style={{ width: "100%", padding: "16px", paddingTop: "12px" }}
    >
      {props.breadcrumbRender && (
        <Row>
          <Col span={24} className="page-header-breadcrumb">
            {props.breadcrumbRender()}
          </Col>
        </Row>
      )}
      <Row align="middle" gutter={[8, 8]}>
        <Col flex="auto" style={{ minWidth: 0 }}>
          <Space size="medium" wrap>
            <Typography.Title level={4} style={{ marginBottom: 0 }}>
              {props.title}
            </Typography.Title>
            <Typography.Text type="secondary">{props.subTitle}</Typography.Text>
          </Space>
        </Col>
        {props.extra && <Col className="page-header-extra">{props.extra}</Col>}
      </Row>
      {props.children && <Row style={{ paddingTop: "12px" }}>{props.children}</Row>}
    </Space>
  );
}

export default PageHeader;
