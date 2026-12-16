# Allow iPhone USB Tethering (172.20.10.0/24) to reach Novastream PC Host on TCP 9840
$ruleName = "Novastream USB Display (TCP 9840)"
if (-not (Get-NetFirewallRule -DisplayName $ruleName -ErrorAction SilentlyContinue)) {
    New-NetFirewallRule `
        -DisplayName $ruleName `
        -Direction Inbound `
        -Protocol TCP `
        -LocalPort 9840 `
        -RemoteAddress "172.20.10.0/24" `
        -Action Allow `
        -Profile Any | Out-Null
    Write-Host "Added firewall rule: $ruleName" -ForegroundColor Green
} else {
    Write-Host "Firewall rule already exists: $ruleName" -ForegroundColor Cyan
}
