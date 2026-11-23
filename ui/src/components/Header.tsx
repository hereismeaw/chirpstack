import type { JSX } from "react";
import { useState, useEffect } from "react";
import { Link, useNavigate } from "react-router";

import { Button, Dropdown, Input, AutoComplete } from "antd";
import { UserOutlined, DownOutlined, QuestionOutlined, MenuOutlined, SearchOutlined } from "@ant-design/icons";

import type { User } from "@chirpstack/chirpstack-api-grpc-web/api/user_pb";
import type { SettingsResponse, GlobalSearchResponse } from "@chirpstack/chirpstack-api-grpc-web/api/internal_pb";
import { GlobalSearchRequest } from "@chirpstack/chirpstack-api-grpc-web/api/internal_pb";

import InternalStore from "../stores/InternalStore";
import SessionStore from "../stores/SessionStore";
import type { MenuProps } from "antd/lib";

const renderTitle = (title: string) => <span>{title}</span>;

const renderItem = (title: string, url: string) => ({
  key: url,
  value: title,
  url,
  label: <Link to={url}>{title}</Link>,
});

interface IProps {
  user: User;
  isMobile?: boolean;
  onMenuToggle?: () => void;
}

function Header({ user, isMobile = false, onMenuToggle }: IProps) {
  const navigate = useNavigate();

  const [settings, setSettings] = useState<SettingsResponse | undefined>(undefined);
  const [searchResult, setSearchResult] = useState<GlobalSearchResponse | undefined>(undefined);
  const [searchToggled, setSearchOpen] = useState<boolean>(false);
  const searchOpen = isMobile && searchToggled;

  useEffect(() => {
    InternalStore.settings((resp: SettingsResponse) => {
      setSettings(resp);
    });
  }, [user]);

  const onSearch = (search: string) => {
    if (search.length < 3) {
      return;
    }

    const req = new GlobalSearchRequest();
    req.setLimit(20);
    req.setSearch(search);

    InternalStore.globalSearch(req, (resp: GlobalSearchResponse) => {
      setSearchResult(resp);
    });
  };

  const onSelect = (_: unknown, _option: unknown) => {
    const option = _option as ReturnType<typeof renderItem>;
    setSearchOpen(false);
    void navigate(option.url);
  };

  const onLogout = () => {
    if (settings === undefined) {
      return;
    }

    const oidc = settings.getOpenidConnect()!;
    const oAuth2 = settings.getOauth2()!;

    if (oidc.getEnabled() && oidc.getLogoutUrl() !== "") {
      SessionStore.logout(false, () => {
        window.location.replace(oidc.getLogoutUrl());
      });
    } else if (oAuth2.getEnabled() && oAuth2.getLogoutUrl() !== "") {
      SessionStore.logout(false, () => {
        window.location.replace(oAuth2.getLogoutUrl());
      });
    } else {
      SessionStore.logout(true, () => {
        void navigate("/login");
      });
    }
  };

  if (settings === undefined) {
    return null;
  }

  const oidcEnabled = settings.getOpenidConnect()!.getEnabled();
  const oAuth2Enabled = settings.getOauth2()!.getEnabled();

  const menu: MenuProps = { items: [] };

  if (isMobile) {
    // The e-mail address does not fit in the header on small screens.
    menu.items!.push({ key: "email", label: user.getEmail(), disabled: true }, { type: "divider" });
  }

  if (!(oidcEnabled || oAuth2Enabled)) {
    menu.items!.push({
      key: "change-pw",
      label: <Link to={`/users/${user.getId()}/password`}>Change password</Link>,
    });
  }

  menu.items!.push({
    key: "logout",
    label: "Logout",
    onClick: onLogout,
  });

  type AutocompleteOption = {
    label: JSX.Element;
    options: ReturnType<typeof renderItem>[];
  };

  const options: AutocompleteOption[] = [
    {
      label: renderTitle("Tenants"),
      options: [],
    },
    {
      label: renderTitle("Gateways"),
      options: [],
    },
    {
      label: renderTitle("Applications"),
      options: [],
    },
    {
      label: renderTitle("Devices"),
      options: [],
    },
  ];

  if (searchResult !== undefined) {
    for (const res of searchResult.getResultList()) {
      if (res.getKind() === "tenant") {
        options[0].options.push(renderItem(res.getTenantName(), `/tenants/${res.getTenantId()}`));
      }

      if (res.getKind() === "gateway") {
        options[1].options.push(
          renderItem(res.getGatewayName(), `/tenants/${res.getTenantId()}/gateways/${res.getGatewayId()}`),
        );
      }

      if (res.getKind() === "application") {
        options[2].options.push(
          renderItem(res.getApplicationName(), `/tenants/${res.getTenantId()}/applications/${res.getApplicationId()}`),
        );
      }

      if (res.getKind() === "device") {
        options[3].options.push(
          renderItem(
            res.getDeviceName(),
            `/tenants/${res.getTenantId()}/applications/${res.getApplicationId()}/devices/${res.getDeviceDevEui()}`,
          ),
        );
      }
    }
  }

  const search = (
    <AutoComplete
      classNames={{ popup: { root: "search-dropdown" } }}
      popupMatchSelectWidth={isMobile ? true : 500}
      options={options}
      showSearch={{ onSearch }}
      onSelect={onSelect}
      style={{ width: isMobile ? "100%" : 500, lineHeight: "32px" }}
    >
      <Input.Search size="medium" placeholder="Search..." autoFocus={isMobile} />
    </AutoComplete>
  );

  return (
    <div className="header-bar">
      <div className="header-left">
        {isMobile && (
          <Button
            type="text"
            className="menu-toggle"
            aria-label="Open navigation"
            icon={<MenuOutlined />}
            onClick={onMenuToggle}
          />
        )}
        <img className="logo" alt="ChirpStack" src="/logo.png" />
      </div>
      <div className="actions">
        {isMobile ? (
          <div className="search">
            <Button
              aria-label="Search"
              type={searchOpen ? "primary" : "default"}
              icon={<SearchOutlined />}
              onClick={() => setSearchOpen(open => !open)}
            />
          </div>
        ) : (
          <div className="search">{search}</div>
        )}
        <div className="help">
          <a href="https://www.chirpstack.io" target="_blank" rel="noreferrer">
            <Button aria-label="Help" icon={<QuestionOutlined />} />
          </a>
        </div>
        <div className="user">
          <Dropdown menu={menu} placement="bottomRight" trigger={["click"]}>
            {isMobile ? (
              <Button type="primary" aria-label="Account" icon={<UserOutlined />} />
            ) : (
              <Button type="primary" icon={<UserOutlined />}>
                {user.getEmail()} <DownOutlined />
              </Button>
            )}
          </Dropdown>
        </div>
      </div>
      {isMobile && searchOpen && <div className="mobile-search">{search}</div>}
    </div>
  );
}

export default Header;
