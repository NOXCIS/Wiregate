# WireGate Kubernetes Deployment

This directory contains Kubernetes manifests for deploying WireGate in a Kubernetes cluster.

## Table of Contents

- [Prerequisites](#prerequisites)
- [Quick Start](#quick-start)
- [Directory Structure](#directory-structure)
- [Deployment Options](#deployment-options)
- [Configuration](#configuration)
- [Access](#access)
- [Maintenance](#maintenance)
- [Troubleshooting](#troubleshooting)

---

## Prerequisites

- Kubernetes cluster (v1.19+)
- `kubectl` configured with cluster access
- Cluster support for:
  - Privileged containers
  - Host networking (for WireGuard)
  - Persistent volumes
- `NET_ADMIN` and `SYS_MODULE` capabilities allowed

---

## Quick Start

### Automated Deployment

```bash
cd k8s
./deploy-all.sh
```

The script will guide you through deployment options.

### Manual Deployment

```bash
# Create namespace
kubectl apply -f namespace.yaml

# Create secrets (edit first!)
kubectl apply -f secrets/

# Create configmaps
kubectl apply -f configmaps/

# Create persistent volumes
kubectl apply -f persistentvolumes/

# Deploy services
kubectl apply -f services/

# Deploy applications
kubectl apply -f deployments/

# Apply network policies
kubectl apply -f network-policies/
```

---

## Directory Structure

```
k8s/
├── configmaps/              # Configuration data
│   ├── cps-patterns-config.yaml
│   ├── dnscrypt-config.yaml
│   ├── env-configmap.yaml
│   ├── postgres-config.yaml
│   ├── redis-config.yaml
│   ├── tor-config.yaml
│   └── wsgi-config.yaml
├── deployments/             # Application deployments
│   ├── postgres-deployment.yaml
│   ├── redis-deployment.yaml
│   └── wiregate-deployment.yaml
├── network-policies/        # Network security policies
│   └── network-policy.yaml
├── persistentvolumes/       # Storage claims
│   ├── pvc-postgres.yaml
│   ├── pvc-redis.yaml
│   └── pvc-wiregate.yaml
├── secrets/                 # Sensitive configuration
│   └── wiregate-secrets.yaml
├── services/                # Service definitions
│   ├── postgres-service.yaml
│   ├── redis-service.yaml
│   └── wiregate-service.yaml
├── deploy-all.sh            # Automated deployment script
├── generate-configmaps.sh   # Generate configmaps from files
├── generate-ssl-certs.sh    # Generate SSL certificates
├── import-custom-ssl-certs.sh
├── update-ssl-certs.sh
└── namespace.yaml           # Namespace definition
```

---

## Deployment Options

### Single Instance

Basic deployment suitable for testing and small deployments:

```bash
./deploy-all.sh
# Select option 1
```

Features:
- SQLite database (simple mode)
- Single WireGate pod
- Persistent storage

### Clustered Deployment

High-availability deployment with shared database:

```bash
./deploy-all.sh
# Select option 2
```

Features:
- PostgreSQL database
- Redis cache
- Multiple WireGate replicas possible
- Shared state across pods

---

## Configuration

### Secrets

Before deploying, update `secrets/wiregate-secrets.yaml`:

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: wiregate-secrets
  namespace: wiregate
type: Opaque
stringData:
  WGD_USER: "admin"
  WGD_PASS: "your-secure-password"
  POSTGRES_PASSWORD: "your-postgres-password"
  REDIS_PASSWORD: "your-redis-password"
```

### Environment Variables

Edit `configmaps/env-configmap.yaml` for WireGate settings:

```yaml
apiVersion: v1
kind: ConfigMap
metadata:
  name: wiregate-env
  namespace: wiregate
data:
  DASHBOARD_TYPE: "scale"
  AMNEZIA_WG: "true"
  WGD_REMOTE_ENDPOINT: "vpn.example.com"
  WGD_REMOTE_ENDPOINT_PORT: "6060"
  WGD_DNS: "1.1.1.1"
  TZ: "UTC"
```

### SSL Certificates

Generate self-signed certificates:

```bash
./generate-ssl-certs.sh
```

Import existing certificates:

```bash
./import-custom-ssl-certs.sh /path/to/cert.pem /path/to/key.pem
```

---

## Access

### Port Forward (Development/Testing)

```bash
# Dashboard access
kubectl port-forward -n wiregate service/wiregate 8443:443

# Then open https://localhost:8443
```

### NodePort (Simple Exposure)

The WireGate service is configured with NodePort by default:

```bash
kubectl get svc -n wiregate wiregate
```

### LoadBalancer (Cloud Providers)

Edit `services/wiregate-service.yaml`:

```yaml
spec:
  type: LoadBalancer
```

### Ingress (Advanced)

Create an Ingress resource for your ingress controller:

```yaml
apiVersion: networking.k8s.io/v1
kind: Ingress
metadata:
  name: wiregate-ingress
  namespace: wiregate
  annotations:
    nginx.ingress.kubernetes.io/backend-protocol: "HTTPS"
spec:
  rules:
  - host: vpn.example.com
    http:
      paths:
      - path: /
        pathType: Prefix
        backend:
          service:
            name: wiregate
            port:
              number: 443
```

---

## Maintenance

### View Logs

```bash
# WireGate logs
kubectl logs -n wiregate deployment/wiregate -f

# PostgreSQL logs
kubectl logs -n wiregate deployment/postgres -f

# Redis logs
kubectl logs -n wiregate deployment/redis -f
```

### Check Pod Status

```bash
kubectl get pods -n wiregate
kubectl describe pod -n wiregate <pod-name>
```

### Scale Deployment

```bash
kubectl scale deployment -n wiregate wiregate --replicas=3
```

> Note: Scaling requires `DASHBOARD_TYPE=scale` with PostgreSQL and Redis.

### Update Image

```bash
kubectl set image deployment/wiregate -n wiregate wiregate=noxcis/wiregate:new-tag
```

### Restart Deployment

```bash
kubectl rollout restart deployment/wiregate -n wiregate
```

---

## Troubleshooting

### Pod Won't Start

1. Check pod events:
   ```bash
   kubectl describe pod -n wiregate <pod-name>
   ```

2. Check for capability issues:
   ```bash
   kubectl logs -n wiregate <pod-name>
   ```

3. Verify secrets are created:
   ```bash
   kubectl get secrets -n wiregate
   ```

### WireGuard Interface Creation Fails

1. Ensure privileged containers are allowed
2. Verify `NET_ADMIN` capability is granted
3. Check if `/dev/net/tun` is accessible

### Database Connection Issues

1. Verify PostgreSQL/Redis pods are running:
   ```bash
   kubectl get pods -n wiregate
   ```

2. Check service endpoints:
   ```bash
   kubectl get endpoints -n wiregate
   ```

3. Test connectivity from WireGate pod:
   ```bash
   kubectl exec -n wiregate deployment/wiregate -- nc -zv postgres 5432
   ```

### Health Check Failures

Check health endpoint:

```bash
kubectl exec -n wiregate deployment/wiregate -- curl -k https://localhost/api/health
```

### Persistent Volume Issues

1. Check PVC status:
   ```bash
   kubectl get pvc -n wiregate
   ```

2. Verify storage class:
   ```bash
   kubectl get storageclass
   ```

---

## Docker Desktop Notes

When running on Docker Desktop Kubernetes:

1. Enable Kubernetes in Docker Desktop settings
2. Use `kubectl config use-context docker-desktop`
3. Port-forward for local access:
   ```bash
   kubectl port-forward -n wiregate service/wiregate 8443:443
   ```

---

## Clean Up

Remove all WireGate resources:

```bash
kubectl delete namespace wiregate
```

This removes all deployments, services, configmaps, secrets, and PVCs in the namespace.

---

## References

- [Main README](../README.md)
- [Configuration Guide](../Docs/CONFIGURATION.md)
- [Installation Guide](../Docs/INSTALLATION.md)
