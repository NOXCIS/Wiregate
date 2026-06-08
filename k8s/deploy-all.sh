#!/bin/bash
# Complete WireGate Kubernetes deployment script

set -euo pipefail

NAMESPACE="wiregate"

echo "🚀 Starting WireGate Kubernetes deployment..."

# Create namespace
echo "📁 Creating namespace..."
kubectl create namespace $NAMESPACE --dry-run=client -o yaml | kubectl apply -f -

# Generate ConfigMaps and Secrets from .env file
echo "🔧 Generating ConfigMaps and Secrets from .env file..."
./generate-configmaps.sh

# Create iptables ConfigMaps
echo "🔧 Creating iptables ConfigMaps..."
./create-iptables-configmaps.sh

# Apply all configurations
echo "⚙️  Applying configurations..."
kubectl apply -f configmaps/
kubectl apply -f secrets/
kubectl apply -f persistentvolumes/
kubectl apply -f services/
kubectl apply -f network-policies/

# Deploy applications
echo "🚀 Deploying applications..."
kubectl apply -f deployments/

# Check for custom SSL certificates after deployment
SSL_CERTS_DIR="./ssl-certs"
if [ -f "$SSL_CERTS_DIR/cert.pem" ] && [ -f "$SSL_CERTS_DIR/key.pem" ]; then
    echo "🔐 Custom SSL certificates found in $SSL_CERTS_DIR/, importing them..."
    ./import-custom-ssl-certs.sh
else
    echo "🔐 No custom SSL certificates found, generating self-signed certificates..."
    ./generate-ssl-certs.sh
fi

# Wait for deployments to be ready
echo "⏳ Waiting for deployments to be ready..."
kubectl wait --namespace=$NAMESPACE --for=condition=ready pod -l app=postgres --timeout=60s
kubectl wait --namespace=$NAMESPACE --for=condition=ready pod -l app=redis --timeout=60s
kubectl wait --namespace=$NAMESPACE --for=condition=ready pod -l app=wiregate --timeout=120s

# Show final status
echo "✅ Deployment complete! Status:"
kubectl get all -n $NAMESPACE

echo ""
echo "🌐 WireGate is accessible at:"
LOADBALANCER_IP=$(kubectl get svc -n $NAMESPACE wiregate -o jsonpath='{.status.loadBalancer.ingress[0].ip}' 2>/dev/null || echo "")

if [ -n "$LOADBALANCER_IP" ]; then
    echo "   Dashboard: https://$LOADBALANCER_IP:6060"
    echo "   WG TCP Tunnel: $LOADBALANCER_IP:443"
    echo "   WireGuard VPN Ports:"
    kubectl get svc -n $NAMESPACE wiregate -o jsonpath='{range .spec.ports[?(@.protocol=="UDP")]}{.name}: {.port}{"\n"}{end}' | while read -r line; do
        if [ -n "$line" ]; then
            port_name=$(echo "$line" | cut -d: -f1 | tr -d ' ')
            port_num=$(echo "$line" | cut -d: -f2 | tr -d ' ')
            echo "     - $port_name: $LOADBALANCER_IP:$port_num"
        fi
    done
fi

# Start port-forward for local access
echo ""
echo "🔗 Starting port-forward for local access..."

# Kill any existing port-forward processes for wiregate
pkill -f "kubectl port-forward.*wiregate.*6060" 2>/dev/null || true
sleep 1

# Start port-forward in background
kubectl port-forward -n $NAMESPACE svc/wiregate 6060:6060 443:443 >/dev/null 2>&1 &
PORT_FORWARD_PID=$!
sleep 2

# Verify port-forward is running
if kill -0 $PORT_FORWARD_PID 2>/dev/null; then
    echo "✅ Port-forward started (PID: $PORT_FORWARD_PID)"
    echo ""
    echo "🌐 WireGate Dashboard: https://localhost:6060"
    echo "🔒 WG TCP Tunnel: localhost:443"
    echo ""
    echo "💡 Port-forward is running in background. To stop it:"
    echo "   kill $PORT_FORWARD_PID"
    echo "   # or: pkill -f 'kubectl port-forward.*wiregate'"
    
    # Try to open browser (macOS)
    if command -v open &> /dev/null; then
        echo ""
        echo "🌍 Opening dashboard in browser..."
        sleep 1
        open "https://localhost:6060" 2>/dev/null || true
    fi
else
    echo "⚠️  Port-forward failed to start. Start manually with:"
    echo "   kubectl port-forward -n wiregate svc/wiregate 6060:6060"
fi
