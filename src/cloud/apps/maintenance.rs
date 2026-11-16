use super::*;
use crate::app_routes::{SavedApp, Status};

const CHECK_INTERVAL: Duration = Duration::from_secs(30);

#[cfg(test)]
mod tests;

impl Backend {
    pub(super) fn remember_cloud_app(&mut self, request: AppRequest, url: String) {
        self.app_check = Some(Instant::now() + CHECK_INTERVAL);
        self.app_status.retain(|status| status.request != request);
        self.app_status.push(Status {
            request,
            url,
            error: None,
        });
    }

    pub(in crate::cloud) fn reset_cloud_apps(&mut self) -> Result<()> {
        self.app_account = None;
        self.app_check = None;
        self.app_status.clear();
        self.suspend_cloud_apps()
    }

    fn saved_cloud_apps(&self) -> Result<Vec<SavedApp>> {
        Ok(self
            .apps()?
            .saved_apps()
            .into_iter()
            .filter(|app| {
                matches!(&app.resource, Resource::Cloud { endpoint, account, .. }
                if endpoint == &self.endpoint && Some(account) == self.app_account.as_ref())
            })
            .collect())
    }

    /// Called only with an authenticated account snapshot. Loading a saved
    /// address alone never authorizes a cloud connection or starts a machine.
    pub(in crate::cloud) fn observe_cloud_apps(
        &mut self,
        identity: &Identity,
        machines: &[Machine],
    ) -> Result<()> {
        if self.app_tenant.is_some() && identity.tenant_id != self.app_tenant {
            return Err("The selected app account changed. Sign in again.".into());
        }
        if self.app_account != identity.tenant_id {
            self.suspend_cloud_apps()?;
            self.app_account = identity.tenant_id.clone();
        }
        let saved = self.saved_cloud_apps()?;
        self.app_check = (!saved.is_empty()).then(|| Instant::now() + CHECK_INTERVAL);
        self.app_status = saved
            .iter()
            .map(|app| {
                let Resource::Cloud { id, .. } = &app.resource else {
                    unreachable!()
                };
                Status {
                    request: AppRequest::Cloud {
                        tenant: self.app_tenant.clone(),
                        id: id.clone(),
                        guest: app.guest,
                    },
                    url: app.url.clone(),
                    error: None,
                }
            })
            .collect();
        if saved.is_empty() {
            return Ok(());
        }
        if !identity.allows("machine:read") || !identity.allows("machine:exec") {
            return Err("This account cannot open the saved machine apps.".into());
        }
        let account = self
            .app_account
            .as_ref()
            .ok_or("This sign-in has no machine account.")?
            .clone();
        // Renew first, then read the current token. No credentials leave this worker.
        let token = self.token(false)?;
        let credentials = self
            .cli
            .clone()
            .unwrap_or_else(|| Credentials::new(self.endpoint.clone(), token));
        let client = smol_cloud::blocking::Client::new(credentials)
            .and_then(|client| client.with_tenant(&account))
            .map_err(super::super::move_machine::cloud_error)?;
        for (index, app) in saved.into_iter().enumerate() {
            let Resource::Cloud { id, .. } = &app.resource else {
                unreachable!()
            };
            let ready = machines.iter().any(|machine| {
                machine.id == *id
                    && machine.is_started()
                    && machine.is_ready()
                    && machine.ports.iter().any(|port| port.port == app.guest)
            });
            let result = if app.held {
                Err("This app is paused for a machine transfer. Finish or recover the transfer first.".into())
            } else if !ready {
                Err(
                    "The machine is stopped, unavailable, or no longer publishes this app port."
                        .into(),
                )
            } else {
                self.apps()?
                    .cloud(&app.resource, app.guest, &client)
                    .map(|_| ())
            };
            if let Err(error) = result {
                self.apps()?.suspend_app(&app.resource, app.guest)?;
                self.app_status[index].error = Some(error);
            }
        }
        Ok(())
    }

    pub(in crate::cloud) fn fail_cloud_apps(&mut self, error: &str) {
        let failure = self
            .suspend_cloud_apps()
            .err()
            .unwrap_or_else(|| error.into());
        for status in &mut self.app_status {
            status.error = Some(failure.clone());
        }
    }

    /// Runs on the existing worker even when the window is hidden. A bounded
    /// account inventory covers all saved ports; there is no per-port polling.
    pub(in crate::cloud) fn maintain_cloud_apps(&mut self) {
        self.app_check = Some(Instant::now() + CHECK_INTERVAL);
        let result = (|| {
            if self.saved_cloud_apps()?.is_empty() {
                self.app_check = None;
                self.app_status.clear();
                return Ok(());
            }
            let tenant = self.app_tenant.clone();
            let identity: Identity =
                decode(&self.request(Method::GET, "/v1/me", tenant.as_deref(), None)?)?;
            if identity.tenant_id != self.app_account {
                return Err("The saved app account changed. Sign in again.".into());
            }
            if !identity.allows("machine:read") || !identity.allows("machine:exec") {
                return Err("This account cannot open the saved machine apps.".into());
            }
            let machines: Vec<Machine> =
                decode(&self.request(Method::GET, "/v1/machines", tenant.as_deref(), None)?)?;
            self.observe_cloud_apps(&identity, &machines)
        })();
        if let Err(error) = result {
            self.fail_cloud_apps(&error);
        }
        // Slow requests must not turn a failed refresh into a tight retry loop.
        if self.app_check.is_some() {
            self.app_check = Some(Instant::now() + CHECK_INTERVAL);
        }
    }
}
