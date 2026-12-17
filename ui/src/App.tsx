import type { ReactElement } from "react";
import React, { useEffect, useState } from "react";
import type { RouterProps } from "react-router";
import { Router, Routes, Route } from "react-router";
import { Drawer, Grid, Layout } from "antd";

import type { User } from "@chirpstack/chirpstack-api-grpc-web/api/user_pb";

import Header from "./components/Header";
import Menu from "./components/Menu";

// dashboard
import Dashboard from "./views/dashboard/Dashboard";

// users
import Login from "./views/users/Login";
import ListUsers from "./views/users/ListUsers";
import CreateUser from "./views/users/CreateUser";
import EditUser from "./views/users/EditUser";
import ChangeUserPassword from "./views/users/ChangeUserPassword";

// tenants
import TenantRedirect from "./views/tenants/TenantRedirect";
import ListTenants from "./views/tenants/ListTenants";
import CreateTenant from "./views/tenants/CreateTenant";
import TenantLoader from "./views/tenants/TenantLoader";

// api keys
import ListAdminApiKeys from "./views/api-keys/ListAdminApiKeys";
import MiotyKeyManagement from "./views/mioty/MiotyKeyManagement";
import CreateAdminApiKey from "./views/api-keys/CreateAdminApiKey";

// regions
import ListRegions from "./views/regions/ListRegions";
import RegionDetails from "./views/regions/RegionDetails";

// device-profiles
import ListDeviceProfileVendors from "./views/device-profiles/ListVendors";
import VendorLoader from "./views/device-profiles/VendorLoader";

// stores
import SessionStore from "./stores/SessionStore";

import history from "./history";

interface IProps extends Omit<RouterProps, "location" | "navigationType" | "navigator"> {
  history: typeof history;
  children: (ReactElement | undefined)[];
}

const CustomRouter = ({ history, ...props }: IProps) => {
  const [state, setState] = useState({
    action: history.action,
    location: history.location,
  });

  React.useLayoutEffect(() => history.listen(setState), [history]);

  return <Router {...props} location={state.location} navigationType={state.action} navigator={history} />;
};

function App() {
  const [user, setUser] = useState<User | undefined>(SessionStore.getUser());
  useEffect(() => {
    const onChange = () => setUser(SessionStore.getUser());
    SessionStore.on("change", onChange);
    return () => {
      SessionStore.removeListener("change", onChange);
    };
  }, []);

  // Below the "lg" breakpoint (992px) the fixed side menu is replaced by a
  // drawer that is opened from the header, so phones and tablets get the full
  // screen width for content.
  const screens = Grid.useBreakpoint();
  const isMobile = screens.lg === false;
  const [navToggled, setNavOpen] = useState<boolean>(false);
  const navOpen = isMobile && navToggled;

  useEffect(() => history.listen(() => setNavOpen(false)), []);

  return (
    <Layout style={{ minHeight: "100vh" }}>
      <CustomRouter history={history}>
        <Routes>
          <Route path="/" element={<TenantRedirect />} />
          <Route path="/login" element={<Login />} />
        </Routes>

        {user && (
          <div>
            <Layout.Header className="layout-header">
              <Header user={user} isMobile={isMobile} onMenuToggle={() => setNavOpen(open => !open)} />
            </Layout.Header>
            <Layout className={isMobile ? "layout layout-mobile" : "layout"}>
              {isMobile ? (
                <Drawer
                  placement="left"
                  size={300}
                  open={navOpen}
                  onClose={() => setNavOpen(false)}
                  closable={false}
                  rootClassName="mobile-nav-drawer"
                  styles={{ body: { padding: "16px 0" } }}
                >
                  <Menu />
                </Drawer>
              ) : (
                <Layout.Sider width="300" theme="light" className="layout-menu">
                  <Menu />
                </Layout.Sider>
              )}
              <Layout.Content className="layout-content" style={{ padding: isMobile ? 12 : 24 }}>
                <Routes>
                  <Route path="/dashboard" element={<Dashboard />} />
                  <Route path="/tenants" element={<ListTenants />} />
                  <Route path="/tenants/create" element={<CreateTenant />} />
                  <Route path="/tenants/:tenantId/*" element={<TenantLoader />} />

                  <Route path="/users" element={<ListUsers />} />
                  <Route path="/users/create" element={<CreateUser />} />
                  <Route path="/users/:userId" element={<EditUser />} />
                  <Route path="/users/:userId/password" element={<ChangeUserPassword />} />

                  <Route path="/api-keys" element={<ListAdminApiKeys />} />
                  <Route path="/mioty/keys" element={<MiotyKeyManagement />} />
                  <Route path="/api-keys/create" element={<CreateAdminApiKey />} />

                  <Route path="/device-profiles/vendors" element={<ListDeviceProfileVendors />} />
                  <Route path="/device-profiles/vendors/:vendorId/*" element={<VendorLoader />} />

                  <Route path="/regions" element={<ListRegions />} />
                  <Route path="/regions/:id" element={<RegionDetails />} />
                </Routes>
              </Layout.Content>
            </Layout>
          </div>
        )}
      </CustomRouter>
    </Layout>
  );
}

export default App;
