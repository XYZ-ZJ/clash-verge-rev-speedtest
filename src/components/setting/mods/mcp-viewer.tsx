import { ContentCopyRounded, RefreshRounded } from '@mui/icons-material'
import {
  Alert,
  Box,
  Button,
  Chip,
  Dialog,
  DialogActions,
  DialogContent,
  DialogContentText,
  DialogTitle,
  List,
  ListItem,
  ListItemText,
  MenuItem,
  Select,
  Stack,
  TextField,
  Typography,
} from '@mui/material'
import { useLockFn } from 'ahooks'
import type { Ref } from 'react'
import { useCallback, useImperativeHandle, useState } from 'react'
import { useTranslation } from 'react-i18next'

import { BaseDialog, type DialogRef, Switch } from '@/components/base'
import { useVerge } from '@/hooks/use-verge'
import {
  ensureMcpKey,
  getMcpOnboardingPrompt,
  getMcpStatus,
  regenerateMcpKey,
  type McpOnboardingInfo,
  type McpRuntimeStatus,
} from '@/services/cmds'
import { showNotice } from '@/services/notice-service'

export function McpViewer({ ref }: { ref?: Ref<DialogRef> }) {
  const { t } = useTranslation()
  const { verge, patchVerge } = useVerge()
  const [open, setOpen] = useState(false)
  const [status, setStatus] = useState<McpRuntimeStatus | null>(null)
  const [onboarding, setOnboarding] = useState<McpOnboardingInfo | null>(null)
  const [portInput, setPortInput] = useState('28890')
  const [confirmNoneMode, setConfirmNoneMode] = useState(false)

  const refreshAll = useCallback(async () => {
    try {
      const [s, o] = await Promise.all([
        getMcpStatus(),
        getMcpOnboardingPrompt(),
      ])
      setStatus(s)
      setOnboarding(o)
      setPortInput(String(s.port))
    } catch (err) {
      showNotice.error(err)
    }
  }, [])

  useImperativeHandle(ref, () => ({
    open: () => {
      setOpen(true)
      void refreshAll()
    },
    close: () => setOpen(false),
  }))

  const onToggleMcp = useLockFn(async (enabled: boolean) => {
    try {
      const mode = verge?.mcp_auth_mode ?? 'token'
      if (enabled && mode === 'token') {
        await ensureMcpKey()
      }
      await patchVerge({ enable_mcp_server: enabled })
      await refreshAll()
    } catch (err) {
      showNotice.error(err)
    }
  })

  const applyAuthMode = useLockFn(async (mode: string) => {
    try {
      if (mode === 'token') {
        await ensureMcpKey()
      }
      await patchVerge({ mcp_auth_mode: mode })
      await refreshAll()
    } catch (err) {
      showNotice.error(err)
    }
  })

  const onSelectAuthMode = (mode: string) => {
    if (mode === 'none') {
      setConfirmNoneMode(true)
      return
    }
    void applyAuthMode(mode)
  }

  const onConfirmNoneMode = useLockFn(async () => {
    setConfirmNoneMode(false)
    await applyAuthMode('none')
  })

  const onCopyToken = useLockFn(async () => {
    try {
      const key = await ensureMcpKey()
      await navigator.clipboard.writeText(key)
      showNotice.success('settings.modals.mcp.notifications.tokenCopied')
    } catch (err) {
      showNotice.error(err)
    }
  })

  const onToggleHighRisk = useLockFn(async (allow: boolean) => {
    try {
      await patchVerge({
        mcp_allow_high_risk: allow,
      })
      await refreshAll()
    } catch (err) {
      showNotice.error(err)
    }
  })

  const onToggleBridgeDiscovery = useLockFn(async (allow: boolean) => {
    try {
      await patchVerge({
        enable_mcp_bridge_discovery: allow,
      })
      await refreshAll()
    } catch (err) {
      showNotice.error(err)
    }
  })

  const onSavePort = useLockFn(async () => {
    const parsed = Number.parseInt(portInput, 10)
    if (!Number.isFinite(parsed) || parsed < 1024 || parsed > 65535) {
      showNotice.error('settings.modals.mcp.notifications.invalidPort')
      return
    }
    try {
      await patchVerge({ mcp_port: parsed })
      await refreshAll()
      showNotice.success('settings.modals.mcp.notifications.portUpdated')
    } catch (err) {
      showNotice.error(err)
    }
  })

  const onRegenerateKey = useLockFn(async () => {
    try {
      await regenerateMcpKey()
      await refreshAll()
      showNotice.success('settings.modals.mcp.notifications.keyRegenerated')
    } catch (err) {
      showNotice.error(err)
    }
  })

  const onCopyPrompt = useCallback(async () => {
    try {
      const info = await getMcpOnboardingPrompt()
      setOnboarding(info)
      await navigator.clipboard.writeText(info.prompt)
      showNotice.success('settings.modals.mcp.notifications.promptCopied')
    } catch (err) {
      showNotice.error(err)
    }
  }, [])

  const enabled = verge?.enable_mcp_server ?? false
  const authMode = verge?.mcp_auth_mode ?? 'token'
  const allowHighRisk = verge?.mcp_allow_high_risk ?? false
  const bridgeDiscovery = verge?.enable_mcp_bridge_discovery ?? false

  return (
    <BaseDialog
      open={open}
      title={t('settings.modals.mcp.title')}
      contentSx={{ width: { xs: 360, sm: 540 } }}
      okBtn={t('shared.actions.close')}
      onClose={() => setOpen(false)}
      onOk={() => setOpen(false)}
      disableCancel
    >
      <List dense>
        <ListItem>
          <ListItemText
            primary={t('settings.modals.mcp.toggles.enable')}
            secondary={
              status?.running
                ? t('settings.modals.mcp.statuses.listeningAt', {
                    url: status.url,
                  })
                : t('settings.modals.mcp.statuses.stopped')
            }
          />
          <Chip
            size="small"
            label={
              status?.running
                ? t('settings.modals.mcp.statuses.running')
                : t('settings.modals.mcp.statuses.stopped')
            }
            color={status?.running ? 'success' : 'default'}
            sx={{ mr: 1 }}
          />
          <Switch
            edge="end"
            checked={enabled}
            onChange={(_, v) => void onToggleMcp(v)}
          />
        </ListItem>

        <ListItem>
          <ListItemText
            primary={t('settings.modals.mcp.fields.authMode')}
            secondary={t('settings.modals.mcp.descriptions.authMode')}
          />
          <Select
            size="small"
            value={authMode}
            onChange={(e) => onSelectAuthMode(e.target.value)}
            sx={{ minWidth: 140 }}
          >
            <MenuItem value="none">
              {t('settings.modals.mcp.options.noKey')}
            </MenuItem>
            <MenuItem value="token">
              {t('settings.modals.mcp.options.bearerToken')}
            </MenuItem>
          </Select>
        </ListItem>

        {authMode === 'none' && (
          <Alert severity="warning" sx={{ mb: 1 }}>
            {t('settings.modals.mcp.warnings.noneMode')}
          </Alert>
        )}

        {authMode === 'token' && (
          <ListItem>
            <ListItemText
              primary={t('settings.modals.mcp.fields.bearerKey')}
              secondary={t('settings.modals.mcp.descriptions.bearerKey')}
            />
            <Stack direction="row" spacing={1} sx={{ alignItems: 'center' }}>
              <TextField
                size="small"
                label={t('settings.modals.mcp.fields.maskedToken')}
                value={status?.maskedToken || '****'}
                slotProps={{ input: { readOnly: true } }}
                sx={{ width: 160, fontFamily: 'monospace' }}
              />
              <Button
                size="small"
                variant="outlined"
                startIcon={<ContentCopyRounded />}
                onClick={() => void onCopyToken()}
              >
                {t('settings.modals.mcp.actions.copyToken')}
              </Button>
              <Button
                size="small"
                startIcon={<RefreshRounded />}
                onClick={() => void onRegenerateKey()}
              >
                {t('settings.modals.mcp.actions.regenerateKey')}
              </Button>
            </Stack>
          </ListItem>
        )}

        <ListItem>
          <ListItemText
            primary={t('settings.modals.mcp.toggles.allowHighRisk')}
            secondary={t('settings.modals.mcp.descriptions.allowHighRisk')}
          />
          <Switch
            edge="end"
            checked={allowHighRisk}
            onChange={(_, v) => void onToggleHighRisk(v)}
          />
        </ListItem>

        <ListItem>
          <ListItemText
            primary={t('settings.modals.mcp.toggles.bridgeDiscovery')}
            secondary={t('settings.modals.mcp.descriptions.bridgeDiscovery')}
          />
          <Switch
            edge="end"
            checked={bridgeDiscovery}
            onChange={(_, v) => void onToggleBridgeDiscovery(v)}
          />
        </ListItem>

        <ListItem>
          <ListItemText primary={t('settings.modals.mcp.fields.localPort')} />
          <Stack direction="row" spacing={1} sx={{ alignItems: 'center' }}>
            <TextField
              size="small"
              value={portInput}
              onChange={(e) => setPortInput(e.target.value)}
              sx={{ width: 100 }}
            />
            <Button
              size="small"
              variant="outlined"
              onClick={() => void onSavePort()}
            >
              {t('settings.modals.mcp.actions.apply')}
            </Button>
          </Stack>
        </ListItem>
      </List>

      <Box sx={{ mt: 1.5 }}>
        <Stack
          direction="row"
          sx={{ mb: 1, justifyContent: 'space-between', alignItems: 'center' }}
        >
          <Typography variant="subtitle2">
            {t('settings.modals.mcp.fields.onboardingPrompt')}
          </Typography>
          <Button
            size="small"
            variant="contained"
            startIcon={<ContentCopyRounded />}
            onClick={() => void onCopyPrompt()}
          >
            {t('settings.modals.mcp.actions.copyPrompt')}
          </Button>
        </Stack>
        <TextField
          multiline
          minRows={4}
          maxRows={8}
          fullWidth
          value={onboarding?.prompt ?? ''}
          slotProps={{ input: { readOnly: true } }}
          sx={{ fontFamily: 'monospace', fontSize: 12 }}
        />
      </Box>

      {(status?.recentAudits?.length ?? 0) > 0 && (
        <Box sx={{ mt: 2 }}>
          <Typography variant="subtitle2" sx={{ mb: 0.5 }}>
            {t('settings.modals.mcp.fields.auditLog')}
          </Typography>
          <List
            dense
            sx={{
              maxHeight: 160,
              overflow: 'auto',
              border: 1,
              borderColor: 'divider',
              borderRadius: 1,
            }}
          >
            {status?.recentAudits.map((entry) => (
              <ListItem key={entry.id} divider>
                <ListItemText
                  primary={`${entry.tool} (${entry.ok ? t('settings.modals.mcp.audit.ok') : t('settings.modals.mcp.audit.fail')}, ${entry.elapsedMs}ms)`}
                  secondary={`${entry.timestamp} — ${entry.summary}`}
                />
              </ListItem>
            ))}
          </List>
        </Box>
      )}

      <Dialog open={confirmNoneMode} onClose={() => setConfirmNoneMode(false)}>
        <DialogTitle>{t('settings.modals.mcp.confirmNone.title')}</DialogTitle>
        <DialogContent>
          <DialogContentText>
            {t('settings.modals.mcp.confirmNone.description')}
          </DialogContentText>
        </DialogContent>
        <DialogActions>
          <Button onClick={() => setConfirmNoneMode(false)}>
            {t('shared.actions.cancel')}
          </Button>
          <Button variant="contained" onClick={() => void onConfirmNoneMode()}>
            {t('shared.actions.confirm')}
          </Button>
        </DialogActions>
      </Dialog>
    </BaseDialog>
  )
}
